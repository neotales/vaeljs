use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::{Compression, Crc};
use tempfile::tempdir;
use vaeljs_std::archive::{
    ArchiveEntryKind, ArchiveErrorCode, ArchiveFormat, ArchiveLimits, CreateOptions, CreateSource,
    ExtractOptions, PackEntry, create_file, detect_format_from_bytes, detect_format_from_path,
    extract_file, list_file, pack_bytes, pack_bytes_with_limits, read_entry_file, unpack_bytes,
};

const ALL_FORMATS: [ArchiveFormat; 6] = [
    ArchiveFormat::Tar,
    ArchiveFormat::TarGz,
    ArchiveFormat::TarZst,
    ArchiveFormat::TarXz,
    ArchiveFormat::TarBz2,
    ArchiveFormat::Zip,
];

fn compress_xz(raw: &[u8]) -> Vec<u8> {
    let mut enc =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(6)).unwrap();
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

fn compress_bz2(raw: &[u8]) -> Vec<u8> {
    let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

/// Patches the LZMA2 dictionary-size property in the first XZ block header
/// to prop `40` (dict size `0xFFFF_FFFF`) and repairs the block-header
/// CRC32, producing a tiny crafted stream that declares a ~4 GiB dictionary.
fn patch_xz_dict_prop_to_huge(mut bytes: Vec<u8>) -> Vec<u8> {
    fn read_varint(bytes: &[u8], pos: &mut usize) -> u64 {
        let mut value: u64 = 0;
        let mut shift = 0u32;
        loop {
            let byte = bytes[*pos];
            *pos += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return value;
            }
            shift += 7;
        }
    }

    assert!(bytes.len() > 12, "xz stream too short to patch");
    let header_start = 12usize;
    let header_size = (bytes[header_start] as usize + 1) * 4;
    let header_end = header_start + header_size;
    let flags = bytes[header_start + 1];
    let mut pos = header_start + 2;
    if flags & 0x40 != 0 {
        let _ = read_varint(&bytes, &mut pos);
    }
    if flags & 0x80 != 0 {
        let _ = read_varint(&bytes, &mut pos);
    }
    // Block Flags low 6 bits hold (filter count - 1); it is not a varint.
    let num_filters = u64::from(flags & 0x3f) + 1;
    for _ in 0..num_filters {
        let filter_id = read_varint(&bytes, &mut pos);
        let props_size = read_varint(&bytes, &mut pos) as usize;
        if filter_id == 0x21 {
            assert!(props_size >= 1, "LZMA2 filter has no dict property");
            bytes[pos] = 40;
            break;
        }
        pos += props_size;
    }
    let mut crc = Crc::new();
    crc.update(&bytes[header_start..header_end - 4]);
    bytes[header_end - 4..header_end].copy_from_slice(&crc.sum().to_le_bytes());
    bytes
}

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
        ArchiveFormat::TarXz => compress_xz(raw_tar),
        ArchiveFormat::TarBz2 => compress_bz2(raw_tar),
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
    assert_eq!(
        ArchiveFormat::parse("tar.xz").unwrap(),
        ArchiveFormat::TarXz
    );
    assert_eq!(ArchiveFormat::parse("TXZ").unwrap(), ArchiveFormat::TarXz);
    assert_eq!(
        ArchiveFormat::parse(" tar.bz2 ").unwrap(),
        ArchiveFormat::TarBz2
    );
    assert_eq!(
        ArchiveFormat::parse("tar.bz").unwrap(),
        ArchiveFormat::TarBz2
    );
    assert_eq!(ArchiveFormat::parse("tbz2").unwrap(), ArchiveFormat::TarBz2);
    assert_eq!(ArchiveFormat::parse("TBZ").unwrap(), ArchiveFormat::TarBz2);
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
        detect_format_from_bytes(&[0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00]),
        Some(ArchiveFormat::TarXz)
    );
    for digit in b'1'..=b'9' {
        assert_eq!(
            detect_format_from_bytes(&[b'B', b'Z', b'h', digit]),
            Some(ArchiveFormat::TarBz2)
        );
    }
    // `BZh` with a non-block-size byte is not bzip2 magic.
    assert_eq!(detect_format_from_bytes(b"BZh0"), None);
    assert_eq!(detect_format_from_bytes(b"BZh"), None);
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
        detect_format_from_path(Path::new("a.tar.xz")),
        Some(ArchiveFormat::TarXz)
    );
    assert_eq!(
        detect_format_from_path(Path::new("A.TXZ")),
        Some(ArchiveFormat::TarXz)
    );
    for name in ["a.tar.bz2", "a.tar.bz", "a.tbz2", "a.tbz", "A.TAR.BZ2"] {
        assert_eq!(
            detect_format_from_path(Path::new(name)),
            Some(ArchiveFormat::TarBz2),
            "path {name}"
        );
    }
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
            ArchiveFormat::TarXz => "tar.xz",
            ArchiveFormat::TarBz2 => "tar.bz2",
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
        ArchiveFormat::TarXz,
        ArchiveFormat::TarBz2,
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
        ArchiveFormat::TarXz,
        ArchiveFormat::TarBz2,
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
        ArchiveFormat::TarXz,
        ArchiveFormat::TarBz2,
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

#[test]
fn xz_bz2_compression_levels_default_valid_and_invalid() {
    let entries = [PackEntry::file("a.txt", b"level payload".to_vec())];

    // XZ: 0..=9 (default 6 when omitted). Level 9 exercises the 64 MiB
    // preset dictionary against the 72 MiB decompressor memory ceiling:
    // our own preset-9 output must remain readable.
    for level in [None, Some(0), Some(6), Some(9)] {
        let packed = pack_bytes(&entries, ArchiveFormat::TarXz, level).unwrap();
        assert_eq!(
            detect_format_from_bytes(&packed),
            Some(ArchiveFormat::TarXz)
        );
        let unpacked = unpack_bytes(&packed, None, &ArchiveLimits::default()).unwrap();
        assert_eq!(unpacked[0].data, b"level payload");
    }
    for bad in [Some(-1), Some(10), Some(100)] {
        let err = pack_bytes(&entries, ArchiveFormat::TarXz, bad).unwrap_err();
        assert_eq!(
            err.code(),
            ArchiveErrorCode::InvalidFormat,
            "xz level {bad:?}"
        );
    }

    // BZ2: 1..=9 (default 6 when omitted); level 0 must be rejected, not
    // passed to `bzip2::Compression::new` (which panics outside 1..=9).
    for level in [None, Some(1), Some(6), Some(9)] {
        let packed = pack_bytes(&entries, ArchiveFormat::TarBz2, level).unwrap();
        assert_eq!(
            detect_format_from_bytes(&packed),
            Some(ArchiveFormat::TarBz2)
        );
        let unpacked = unpack_bytes(&packed, None, &ArchiveLimits::default()).unwrap();
        assert_eq!(unpacked[0].data, b"level payload");
    }
    for bad in [Some(-1), Some(0), Some(10)] {
        let err = pack_bytes(&entries, ArchiveFormat::TarBz2, bad).unwrap_err();
        assert_eq!(
            err.code(),
            ArchiveErrorCode::InvalidFormat,
            "bz2 level {bad:?}"
        );
    }

    // The same rejection applies on the `create_file` path, before any
    // destination file is produced.
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("src.txt");
    fs::write(&src, b"data").unwrap();
    for (name, format, level) in [
        ("bad.tar.xz", ArchiveFormat::TarXz, 10),
        ("bad.tar.bz2", ArchiveFormat::TarBz2, 0),
    ] {
        let dest = tmp.path().join(name);
        let err = create_file(
            &dest,
            &[CreateSource::new(&src)],
            &CreateOptions {
                format: Some(format),
                level: Some(level),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::InvalidFormat);
        assert!(!dest.exists(), "invalid level must not create {name}");
    }
}

#[test]
fn xz_huge_dictionary_declared_in_tiny_file_rejected_before_allocation() {
    let entries = [
        PackEntry::dir("pkg"),
        PackEntry::file("pkg/hello.txt", b"hello archive".to_vec()),
    ];
    let valid = pack_bytes(&entries, ArchiveFormat::TarXz, None).unwrap();
    assert!(unpack_bytes(&valid, None, &ArchiveLimits::default()).is_ok());

    let crafted = patch_xz_dict_prop_to_huge(valid);
    assert!(
        crafted.len() < 4096,
        "crafted huge-dict stream should stay tiny, got {} bytes",
        crafted.len()
    );
    assert_eq!(
        detect_format_from_bytes(&crafted),
        Some(ArchiveFormat::TarXz)
    );

    // The 72 MiB `new_mem_limit` ceiling rejects the ~4 GiB declared
    // dictionary before allocation; the guard surfaces it as a limit error.
    let err = unpack_bytes(
        &crafted,
        Some(ArchiveFormat::TarXz),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::LimitExceeded, "{err}");

    // Same fail-closed behaviour through the on-disk streaming path.
    let tmp = tempdir().unwrap();
    let archive_path = tmp.path().join("crafted.tar.xz");
    fs::write(&archive_path, &crafted).unwrap();
    let list_err = list_file(&archive_path, None, &ArchiveLimits::default()).unwrap_err();
    assert_eq!(
        list_err.code(),
        ArchiveErrorCode::LimitExceeded,
        "{list_err}"
    );
}

#[test]
fn xz_bz2_concatenated_streams_decode_as_one_tar_stream() {
    let entries = [
        PackEntry::file("a.txt", b"first half payload".to_vec()),
        PackEntry::file("dir/b.txt", vec![7u8; 3000]),
    ];
    let raw_tar = pack_bytes(&entries, ArchiveFormat::Tar, None).unwrap();
    let split = (raw_tar.len() / 2 / 512) * 512;
    assert!(split > 0 && split < raw_tar.len());

    let mut xz_concat = compress_xz(&raw_tar[..split]);
    xz_concat.extend_from_slice(&compress_xz(&raw_tar[split..]));
    let unpacked = unpack_bytes(&xz_concat, None, &ArchiveLimits::default()).unwrap();
    assert_eq!(unpacked.len(), 2);
    assert_eq!(unpacked[0].data, b"first half payload");
    assert_eq!(unpacked[1].data, vec![7u8; 3000]);

    let mut bz2_concat = compress_bz2(&raw_tar[..split]);
    bz2_concat.extend_from_slice(&compress_bz2(&raw_tar[split..]));
    let unpacked = unpack_bytes(&bz2_concat, None, &ArchiveLimits::default()).unwrap();
    assert_eq!(unpacked.len(), 2);
    assert_eq!(unpacked[0].data, b"first half payload");
    assert_eq!(unpacked[1].data, vec![7u8; 3000]);
}

#[test]
fn xz_bz2_corrupted_and_truncated_streams_rejected() {
    let entries = [PackEntry::file("a.txt", b"corrupt me payload".to_vec())];
    for fmt in [ArchiveFormat::TarXz, ArchiveFormat::TarBz2] {
        let valid = pack_bytes(&entries, fmt, None).unwrap();

        let mut corrupted = valid.clone();
        let mid = corrupted.len() / 2;
        corrupted[mid] ^= 0xff;
        let err = unpack_bytes(&corrupted, Some(fmt), &ArchiveLimits::default()).unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::InvalidArchive, "{fmt}: {err}");

        let truncated = &valid[..valid.len() / 2];
        let err = unpack_bytes(truncated, Some(fmt), &ArchiveLimits::default()).unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::InvalidArchive, "{fmt}: {err}");

        // Trailing garbage after the final stream/member is rejected by
        // the concatenated-stream decoders as an invalid archive.
        let mut with_garbage = valid.clone();
        with_garbage.extend_from_slice(b"garbage");
        let err = unpack_bytes(&with_garbage, Some(fmt), &ArchiveLimits::default()).unwrap_err();
        assert_eq!(err.code(), ArchiveErrorCode::InvalidArchive, "{fmt}: {err}");
    }
}

#[test]
fn xz_bz2_alias_extensions_infer_format_on_create() {
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("src.txt");
    fs::write(&src, b"alias payload").unwrap();

    for (file_name, expected) in [
        ("bundle.tar.xz", ArchiveFormat::TarXz),
        ("bundle.txz", ArchiveFormat::TarXz),
        ("bundle.tar.bz2", ArchiveFormat::TarBz2),
        ("bundle.tar.bz", ArchiveFormat::TarBz2),
        ("bundle.tbz2", ArchiveFormat::TarBz2),
        ("bundle.tbz", ArchiveFormat::TarBz2),
    ] {
        let dest = tmp.path().join(file_name);
        let res =
            create_file(&dest, &[CreateSource::new(&src)], &CreateOptions::default()).unwrap();
        assert_eq!(res.format, expected, "{file_name}");
        let listed = list_file(&dest, None, &ArchiveLimits::default()).unwrap();
        assert!(listed.iter().any(|e| e.path == "src.txt"), "{file_name}");
        let read_back = read_entry_file(&dest, "src.txt", None, &ArchiveLimits::default()).unwrap();
        assert_eq!(read_back, b"alias payload", "{file_name}");
    }
}

/// Audit H1 regression: 100 concatenated empty 14-byte `BZh9` members must
/// abort with `LimitExceeded` (`MAX_BZ2_MEMBERS = 64`), not decode forever.
#[test]
fn bz2_more_than_64_empty_members_rejected_as_limit_exceeded() {
    let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::new(9));
    enc.write_all(b"").unwrap();
    let empty_member = enc.finish().unwrap();
    assert_eq!(empty_member.len(), 14);
    assert_eq!(&empty_member[..4], b"BZh9");

    let mut data = Vec::new();
    for _ in 0..100 {
        data.extend_from_slice(&empty_member);
    }
    let err = unpack_bytes(
        &data,
        Some(ArchiveFormat::TarBz2),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::LimitExceeded, "{err}");

    // Same fail-closed behaviour through the on-disk streaming path.
    let tmp = tempdir().unwrap();
    let archive_path = tmp.path().join("many-empty.tar.bz2");
    fs::write(&archive_path, &data).unwrap();
    let list_err = list_file(&archive_path, None, &ArchiveLimits::default()).unwrap_err();
    assert_eq!(
        list_err.code(),
        ArchiveErrorCode::LimitExceeded,
        "{list_err}"
    );
}

/// Audit H2 regression: the XZ zero-output watchdog must abort with
/// `LimitExceeded` when compressed input beyond the 128 KiB XZ burst
/// ceiling is consumed without producing any decompressed output — via
/// trailing stream padding and via concatenated empty XZ streams (the
/// latter now trips the 64-stream cap long before the burst ceiling).
#[test]
fn xz_zero_output_padding_and_empty_streams_rejected_as_limit_exceeded() {
    let entries = [PackEntry::file("a.txt", b"watchdog payload".to_vec())];
    let valid = pack_bytes(&entries, ArchiveFormat::TarXz, None).unwrap();

    // (a) 256 KiB of zero stream padding after a complete XZ stream: past
    // the 128 KiB burst ceiling, so the shared watchdog aborts even
    // though the padding is 4-byte aligned.
    let mut padded = valid.clone();
    padded.resize(valid.len() + 256 * 1024, 0);
    let err = unpack_bytes(
        &padded,
        Some(ArchiveFormat::TarXz),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::LimitExceeded, "{err}");

    // Same fail-closed behaviour through the on-disk streaming path.
    let tmp = tempdir().unwrap();
    let archive_path = tmp.path().join("padded.tar.xz");
    fs::write(&archive_path, &padded).unwrap();
    let list_err = list_file(&archive_path, None, &ArchiveLimits::default()).unwrap_err();
    assert_eq!(
        list_err.code(),
        ArchiveErrorCode::LimitExceeded,
        "{list_err}"
    );

    // (b) >128 KiB of concatenated empty XZ streams. The 64-stream cap
    // trips first; either bound surfaces as `LimitExceeded`.
    let empty_stream = compress_xz(b"");
    let mut many = Vec::new();
    while many.len() <= 256 * 1024 {
        many.extend_from_slice(&empty_stream);
    }
    let err =
        unpack_bytes(&many, Some(ArchiveFormat::TarXz), &ArchiveLimits::default()).unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::LimitExceeded, "{err}");

    // Legitimate small (4-byte-aligned) stream padding is still accepted.
    let mut small_pad = valid;
    small_pad.resize(small_pad.len() + 8, 0);
    let unpacked = unpack_bytes(
        &small_pad,
        Some(ArchiveFormat::TarXz),
        &ArchiveLimits::default(),
    )
    .unwrap();
    assert_eq!(unpacked.len(), 1);
    assert_eq!(unpacked[0].data, b"watchdog payload");
}

/// Audit M3 regression: packing an empty archive at preset 9 must clamp the
/// XZ dictionary to the known TAR size instead of allocating the preset-9
/// encoder (~674 MiB). Completing quickly with a tiny stream and a clean
/// round-trip proves the dict clamp; the generous time bound only guards
/// against gross regressions.
#[test]
fn xz_empty_pack_at_level9_clamps_dictionary_and_round_trips() {
    let started = std::time::Instant::now();
    let packed = pack_bytes_with_limits(
        &[],
        ArchiveFormat::TarXz,
        Some(9),
        &ArchiveLimits::default(),
    )
    .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "empty tar.xz level 9 pack took {:?}",
        started.elapsed()
    );
    assert!(packed.len() < 4096, "empty tar.xz should stay tiny");
    let unpacked = unpack_bytes(&packed, None, &ArchiveLimits::default()).unwrap();
    assert!(unpacked.is_empty());
}

/// Deterministic incompressible bytes (xorshift64*) for round-trip tests
/// that must produce maximal silent stretches in the XZ/BZ2 decoders.
fn incompressible_bytes(len: usize) -> Vec<u8> {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let value = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.truncate(len);
    out
}

fn xz_crc32_le(data: &[u8]) -> [u8; 4] {
    let mut crc = Crc::new();
    crc.update(data);
    crc.sum().to_le_bytes()
}

fn push_xz_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

/// Builds a single CRC32-checked XZ stream whose blocks carry the given
/// payloads, each encoded as one LZMA2 uncompressed chunk (or, for an
/// empty payload, a bare LZMA2 end marker). Lets tests craft block-level
/// shapes no stock encoder emits (empty blocks, 1-byte blocks).
fn craft_xz_stream(block_payloads: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    let flags = [0u8, 1u8]; // CheckType::CRC32
    out.extend_from_slice(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]);
    out.extend_from_slice(&flags);
    out.extend_from_slice(&xz_crc32_le(&flags));

    let mut records: Vec<(usize, usize)> = Vec::new();
    for &payload in block_payloads {
        assert!(
            payload.len() <= 0x1_0000,
            "one uncompressed LZMA2 chunk max"
        );
        let mut lzma2 = Vec::new();
        if payload.is_empty() {
            lzma2.push(0x00);
        } else {
            let size_minus_one = u16::try_from(payload.len() - 1).unwrap();
            lzma2.push(0x01); // uncompressed chunk, dictionary reset
            lzma2.extend_from_slice(&size_minus_one.to_be_bytes());
            lzma2.extend_from_slice(payload);
            lzma2.push(0x00); // LZMA2 end marker
        }
        // 12-byte block header: size indicator 2, flags 0 (one filter, no
        // block sizes), LZMA2 filter 0x21 with one property byte 0
        // (4 KiB dictionary), zero padding, then the header CRC32.
        let mut header = vec![2u8, 0x00, 0x21, 0x01, 0x00, 0, 0, 0];
        header.extend_from_slice(&xz_crc32_le(&header));
        assert_eq!(header.len(), 12);
        out.extend_from_slice(&header);
        out.extend_from_slice(&lzma2);
        let pad = (4 - ((header.len() + lzma2.len()) % 4)) % 4;
        out.resize(out.len() + pad, 0);
        out.extend_from_slice(&xz_crc32_le(payload));
        records.push((header.len() + lzma2.len() + 4, payload.len()));
    }

    let mut index = vec![0u8];
    push_xz_varint(&mut index, records.len() as u64);
    for &(unpadded, uncompressed) in &records {
        push_xz_varint(&mut index, unpadded as u64);
        push_xz_varint(&mut index, uncompressed as u64);
    }
    let pad = (4 - (index.len() % 4)) % 4;
    index.resize(index.len() + pad, 0);
    index.extend_from_slice(&xz_crc32_le(&index));
    assert_eq!(index.len() % 4, 0);
    out.extend_from_slice(&index);

    let backward_size = u32::try_from(index.len() / 4 - 1).unwrap();
    let mut footer_tail = Vec::new();
    footer_tail.extend_from_slice(&backward_size.to_le_bytes());
    footer_tail.extend_from_slice(&flags);
    out.extend_from_slice(&xz_crc32_le(&footer_tail));
    out.extend_from_slice(&footer_tail);
    out.extend_from_slice(b"YZ");
    out
}

/// Security R2 H1 regression: a 1-byte-drip XZ bomb (empty blocks
/// interspersed with 1-byte output blocks) must abort as
/// `LimitExceeded` under the token-bucket watchdog — the old full-reset
/// watchdog let each 1-byte output reset the counter — and more than 64
/// concatenated XZ streams must abort as `LimitExceeded` under the
/// stream cap.
#[test]
fn xz_one_byte_drip_empty_blocks_and_many_streams_rejected_as_limit_exceeded() {
    use std::io::Read as _;

    // The hand-crafted builder itself is well-formed.
    let small = craft_xz_stream(&[b"", b"A", b"", b"BC"]);
    let mut decoded = Vec::new();
    lzma_rust2::XzReader::new(small.as_slice(), false)
        .read_to_end(&mut decoded)
        .unwrap();
    assert_eq!(decoded, b"ABC");

    // One empty block (20 compressed bytes on the wire) before every
    // single output byte of a valid TAR stream (512-byte header plus a
    // 16 KiB file payload), all inside one XZ stream: 17,920 empty blocks
    // (358,400 compressed bytes) interspersed with 17,920 1-byte output
    // blocks. The output must be a valid TAR stream so the reader keeps
    // consuming payload instead of failing the header checksum first.
    // Every output byte credits only 2 bytes of slack, so the net drain
    // is ~42 bytes per output byte and the 128 KiB burst ceiling is
    // exhausted after roughly 3,000 output bytes — under the old
    // full-reset watchdog each 1-byte output reset the counter and the
    // whole stream decoded unchecked.
    let tar_bytes = build_raw_tar_entry(b"drip.bin", b'0', &vec![0x5au8; 16 * 1024], None);
    let mut blocks: Vec<&[u8]> = Vec::with_capacity(tar_bytes.len() * 2);
    for i in 0..tar_bytes.len() {
        blocks.push(b"");
        blocks.push(&tar_bytes[i..i + 1]);
    }
    let bomb = craft_xz_stream(&blocks);
    assert!(
        bomb.len() > 256 * 1024,
        "drip bomb should exceed 256 KiB compressed, got {}",
        bomb.len()
    );
    let err =
        unpack_bytes(&bomb, Some(ArchiveFormat::TarXz), &ArchiveLimits::default()).unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::LimitExceeded, "{err}");

    // >64 concatenated (empty) XZ streams trip the stream cap.
    let empty_stream = compress_xz(b"");
    let mut many_streams = Vec::new();
    for _ in 0..100 {
        many_streams.extend_from_slice(&empty_stream);
    }
    let err = unpack_bytes(
        &many_streams,
        Some(ArchiveFormat::TarXz),
        &ArchiveLimits::default(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::LimitExceeded, "{err}");
}

/// Reviewer R2 / Security R2 M1 regression: valid incompressible
/// `.tar.xz`/`.tar.bz2` archives must survive the per-format burst
/// ceilings — a level-9 BZ2 block is ~900 KiB compressed before byte 0,
/// and a maximal XZ LZMA2 chunk plus block header exceeds 64 KiB before
/// byte 0 — at default and high levels, in memory and on disk.
#[test]
fn xz_bz2_incompressible_round_trip_at_default_and_high_levels() {
    let data = incompressible_bytes(512 * 1024);
    let entries = vec![PackEntry::file("random.bin", data.clone())];

    for (fmt, levels) in [
        (ArchiveFormat::TarBz2, &[None, Some(9)][..]),
        (ArchiveFormat::TarXz, &[None, Some(6), Some(9)][..]),
    ] {
        for &level in levels {
            let packed =
                pack_bytes_with_limits(&entries, fmt, level, &ArchiveLimits::default()).unwrap();
            assert!(
                packed.len() > 256 * 1024,
                "incompressible {fmt} level {level:?} should stay large, got {}",
                packed.len()
            );
            let unpacked = unpack_bytes(&packed, Some(fmt), &ArchiveLimits::default()).unwrap();
            assert_eq!(unpacked.len(), 1, "{fmt} level {level:?}");
            assert_eq!(unpacked[0].path, "random.bin");
            assert_eq!(unpacked[0].data, data, "{fmt} level {level:?}");
        }
    }

    // Same round-trip through the on-disk streaming path.
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("random.bin");
    fs::write(&src, &data).unwrap();
    for (idx, (fmt, ext, level)) in [
        (ArchiveFormat::TarBz2, "tar.bz2", None),
        (ArchiveFormat::TarBz2, "tar.bz2", Some(9)),
        (ArchiveFormat::TarXz, "tar.xz", None),
        (ArchiveFormat::TarXz, "tar.xz", Some(6)),
        (ArchiveFormat::TarXz, "tar.xz", Some(9)),
    ]
    .iter()
    .enumerate()
    {
        let archive_path = tmp.path().join(format!("incompressible_{idx}.{ext}"));
        create_file(
            &archive_path,
            &[CreateSource::new(&src)],
            &CreateOptions {
                format: Some(*fmt),
                level: *level,
                ..Default::default()
            },
        )
        .unwrap();

        let listed = list_file(&archive_path, None, &ArchiveLimits::default()).unwrap();
        assert_eq!(listed.len(), 1, "{fmt} level {level:?}");
        assert_eq!(listed[0].path, "random.bin");

        let read_back =
            read_entry_file(&archive_path, "random.bin", None, &ArchiveLimits::default()).unwrap();
        assert_eq!(read_back, data, "{fmt} level {level:?}");

        let dest = tmp.path().join(format!("incompressible_out_{idx}"));
        extract_file(
            &archive_path,
            &dest,
            &ExtractOptions {
                format: Some(*fmt),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            fs::read(dest.join("random.bin")).unwrap(),
            data,
            "{fmt} level {level:?}"
        );
    }
}

/// Security R2 L1 regression: 0-byte BZ2 input is an invalid archive, not
/// a clean empty TAR stream.
#[test]
fn bz2_zero_byte_input_rejected_as_invalid_archive() {
    let err =
        unpack_bytes(&[], Some(ArchiveFormat::TarBz2), &ArchiveLimits::default()).unwrap_err();
    assert_eq!(err.code(), ArchiveErrorCode::InvalidArchive, "{err}");
}

/// Reviewer R2: existing formats keep clamping out-of-range levels on the
/// direct Rust API (the JS host layer rejects them separately); only the
/// new `tar.xz`/`tar.bz2` validators reject.
#[test]
fn existing_formats_clamp_out_of_range_levels_on_rust_api() {
    let entries = [PackEntry::file("a.txt", b"clamp payload".to_vec())];
    for (fmt, level) in [
        (ArchiveFormat::TarGz, Some(100)),
        (ArchiveFormat::TarGz, Some(-1)),
        (ArchiveFormat::TarZst, Some(-1)),
        (ArchiveFormat::Zip, Some(100)),
        (ArchiveFormat::Zip, Some(-1)),
    ] {
        let packed = pack_bytes(&entries, fmt, level).unwrap();
        let unpacked = unpack_bytes(&packed, Some(fmt), &ArchiveLimits::default()).unwrap();
        assert_eq!(unpacked[0].data, b"clamp payload", "{fmt} level {level:?}");
    }
}
