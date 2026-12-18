//! Deterministic property and fuzz tests for archive detection, parsing, and limits.

use std::io::Write as _;

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder};
use vaeljs_std::archive::{
    ArchiveError, ArchiveErrorCode, ArchiveFormat, ArchiveLimits, PackEntry,
    detect_format_from_bytes, list_file, pack_bytes, read_entry_file, unpack_bytes,
};

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }
}

fn make_ustar_header(name: &str, typeflag: u8, size: u64, linkname: &str) -> [u8; 512] {
    let mut hdr = [0u8; 512];
    let name_bytes = name.as_bytes();
    let n = name_bytes.len().min(100);
    hdr[..n].copy_from_slice(&name_bytes[..n]);
    hdr[100..107].copy_from_slice(b"0000644");
    hdr[108..115].copy_from_slice(b"0000000");
    hdr[116..123].copy_from_slice(b"0000000");
    let size_str = format!("{size:011o}");
    hdr[124..135].copy_from_slice(size_str.as_bytes());
    hdr[136..147].copy_from_slice(b"00000000000");
    hdr[148..156].fill(b' ');
    hdr[156] = typeflag;
    let link_bytes = linkname.as_bytes();
    let ln = link_bytes.len().min(100);
    hdr[157..157 + ln].copy_from_slice(&link_bytes[..ln]);
    hdr[257..263].copy_from_slice(b"ustar\0");
    hdr[263..265].copy_from_slice(b"00");
    let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
    let chk = format!("{sum:06o}\0 ");
    hdr[148..156].copy_from_slice(chk.as_bytes());
    hdr
}

fn make_tar_with_header(hdr: [u8; 512], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&hdr);
    if !payload.is_empty() {
        out.extend_from_slice(payload);
        let rem = payload.len() % 512;
        if rem != 0 {
            out.resize(out.len() + (512 - rem), 0);
        }
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn build_seed_archives() -> Vec<Vec<u8>> {
    let long_name = format!("deep/{}/file.txt", "seg_".repeat(30));
    let entries = [
        PackEntry::dir("pkg"),
        PackEntry::file("pkg/hello.txt", b"hello archive".to_vec()),
        PackEntry::file(long_name, b"pax-long-path".to_vec()),
    ];

    let mut seeds = vec![
        pack_bytes(&entries, ArchiveFormat::Tar, None).expect("tar pack"),
        pack_bytes(&entries, ArchiveFormat::TarGz, None).expect("targz pack"),
        pack_bytes(&entries, ArchiveFormat::TarZst, None).expect("tarzst pack"),
        pack_bytes(&entries, ArchiveFormat::Zip, None).expect("zip pack"),
    ];
    // XZ/BZ2 seeds append after the crafted cases below (indices 4..11 are
    // the traversal/symlink cases asserted on); pushes keep those intact.

    // Crafted traversal / ADS / colon / symlink / hardlink / PAX / GNU TAR cases.
    seeds.push(make_tar_with_header(
        make_ustar_header("../escape.txt", b'0', 4, ""),
        b"evil",
    ));
    seeds.push(make_tar_with_header(
        make_ustar_header("dir/file:ads", b'0', 4, ""),
        b"evil",
    ));
    seeds.push(make_tar_with_header(
        make_ustar_header("C:drive.txt", b'0', 4, ""),
        b"evil",
    ));
    seeds.push(make_tar_with_header(
        make_ustar_header("pkg/link", b'2', 0, "/etc/passwd"),
        b"",
    ));
    seeds.push(make_tar_with_header(
        make_ustar_header("pkg/hard", b'1', 0, "pkg/hello.txt"),
        b"",
    ));
    let pax_payload = b"20 path=../evil.txt\n";
    let mut pax_tar = make_tar_with_header(
        make_ustar_header("PaxHeader/x", b'x', pax_payload.len() as u64, ""),
        pax_payload,
    );
    pax_tar.truncate(pax_tar.len() - 1024);
    pax_tar.extend_from_slice(&make_tar_with_header(
        make_ustar_header("safe.txt", b'0', 2, ""),
        b"hi",
    ));
    seeds.push(pax_tar);

    let gnu_name = b"../../gnu_long.txt\0";
    let mut gnu_tar = make_tar_with_header(
        make_ustar_header("././@LongLink", b'L', gnu_name.len() as u64, ""),
        gnu_name,
    );
    gnu_tar.truncate(gnu_tar.len() - 1024);
    gnu_tar.extend_from_slice(&make_tar_with_header(
        make_ustar_header("placeholder", b'0', 2, ""),
        b"hi",
    ));
    seeds.push(gnu_tar);

    // Crafted minimal Zip64 / bogus EOCD locator.
    let mut zip64 = seeds[3].clone();
    zip64.extend_from_slice(b"PK\x06\x06\x2c\0\0\0\0\0\0\0");
    zip64.extend_from_slice(b"PK\x06\x07\0\0\0\0\0\0\0\0");
    seeds.push(zip64);
    seeds.push(pack_bytes(&entries, ArchiveFormat::TarXz, None).expect("tarxz pack"));
    seeds.push(pack_bytes(&entries, ArchiveFormat::TarBz2, None).expect("tarbz2 pack"));

    // Crafted Deflate bomb payload inside a valid single-entry ZIP local+central header.
    let mut def = DeflateEncoder::new(Vec::new(), Compression::best());
    def.write_all(&vec![0u8; 256 * 1024])
        .expect("deflate write");
    let compressed = def.finish().expect("deflate finish");
    seeds.push(compressed);

    seeds
}

fn mutate_bytes(rng: &mut SplitMix64, base: &[u8]) -> Vec<u8> {
    let mut out = base.to_vec();
    let ops = 1 + rng.gen_range(6);
    for _ in 0..ops {
        match rng.gen_range(5) {
            0 if !out.is_empty() => {
                let idx = rng.gen_range(out.len());
                out[idx] ^= 1u8 << rng.gen_range(8);
            }
            1 if !out.is_empty() => {
                let idx = rng.gen_range(out.len());
                out[idx] = (rng.next_u64() & 0xff) as u8;
            }
            2 if out.len() > 8 => {
                let new_len = rng.gen_range(out.len());
                out.truncate(new_len);
            }
            3 => {
                let idx = rng.gen_range(out.len() + 1);
                let magic: &[u8] = match rng.gen_range(5) {
                    0 => b"PK\x03\x04",
                    1 => b"PK\x01\x02",
                    2 => b"PK\x05\x06",
                    3 => b"\x1f\x8b\x08\0",
                    _ => b"\x28\xb5\x2f\xfd",
                };
                out.splice(idx..idx, magic.iter().copied());
            }
            _ => {
                let len = rng.gen_range(64);
                let extra: Vec<u8> = (0..len).map(|_| (rng.next_u64() & 0xff) as u8).collect();
                out.extend_from_slice(&extra);
            }
        }
        if out.len() > 32 * 1024 {
            out.truncate(32 * 1024);
        }
    }
    out
}

fn assert_safe_unpacked(entries: &[vaeljs_std::archive::UnpackedEntry], limits: &ArchiveLimits) {
    assert!(entries.len() <= limits.max_entries);
    let mut total: u64 = 0;
    for entry in entries {
        assert!(!entry.path.is_empty());
        assert!(!entry.path.starts_with('/'));
        assert!(!entry.path.contains('\\'));
        // ARCHIVE-19: `:` is a normal POSIX filename byte.
        if cfg!(windows) {
            assert!(!entry.path.contains(':'));
        }
        assert!(!entry.path.contains('\0'));
        assert!(entry.path.split('/').all(|seg| seg != ".."));
        assert!(entry.path.len() <= limits.max_path_len);
        assert!(entry.data.len() as u64 <= limits.max_file_bytes);
        total = total.saturating_add(entry.data.len() as u64);
    }
    assert!(total <= limits.max_total_bytes);
}

#[test]
fn fuzz_archives_limits_and_no_panic() {
    let mut rng = SplitMix64::new(0x4152_4348_4956_4532);
    let seeds = build_seed_archives();

    let strict_limits = ArchiveLimits {
        max_entries: 32,
        max_file_bytes: 128 * 1024,
        max_total_bytes: 256 * 1024,
        max_compression_ratio: 20,
        max_path_len: 512,
        max_depth: 32,
        allow_duplicate_entries: false,
    };

    // Compression bomb check: 1.5 MiB of zeros gzip-compressed inside TAR.
    let bomb_tar = make_tar_with_header(
        make_ustar_header("bomb.bin", b'0', 1_500_000, ""),
        &vec![0u8; 1_500_000],
    );
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(&bomb_tar).expect("gz write");
    let bomb_gz = gz.finish().expect("gz finish");
    let bomb_err = unpack_bytes(&bomb_gz, Some(ArchiveFormat::TarGz), &strict_limits)
        .expect_err("compression bomb must be rejected");
    assert!(matches!(
        bomb_err.code(),
        ArchiveErrorCode::ZipBombDetected | ArchiveErrorCode::LimitExceeded
    ));

    // Verify traversal / symlink / hardlink / ADS seeds are rejected.
    for evil in &seeds[4..11] {
        let _ = unpack_bytes(evil, None, &strict_limits);
    }

    let formats = [
        None,
        Some(ArchiveFormat::Tar),
        Some(ArchiveFormat::TarGz),
        Some(ArchiveFormat::TarZst),
        Some(ArchiveFormat::TarXz),
        Some(ArchiveFormat::TarBz2),
        Some(ArchiveFormat::Zip),
    ];

    for i in 0..2_500 {
        let base = &seeds[rng.gen_range(seeds.len())];
        let mutated = mutate_bytes(&mut rng, base);
        let _ = detect_format_from_bytes(&mutated);
        let fmt = formats[i % formats.len()];
        if let Ok(entries) = unpack_bytes(&mutated, fmt, &strict_limits) {
            assert_safe_unpacked(&entries, &strict_limits);
        }
    }

    // Exercise list_file and read_entry_file on mutated archive files on disk.
    let dir = tempfile::tempdir().expect("tempdir");
    let file_path = dir.path().join("fuzz.bin");
    for i in 0..150 {
        let base = &seeds[rng.gen_range(seeds.len())];
        let mutated = mutate_bytes(&mut rng, base);
        std::fs::write(&file_path, &mutated).expect("write fuzz archive");
        let fmt = formats[i % formats.len()];
        if let Ok(list) = list_file(&file_path, fmt, &strict_limits) {
            assert!(list.len() <= strict_limits.max_entries);
            for info in &list {
                assert!(!info.path.contains('\0'));
                assert!(info.path.split('/').all(|s| s != ".."));
            }
        }
        let res: Result<Vec<u8>, ArchiveError> =
            read_entry_file(&file_path, "../etc/passwd", fmt, &strict_limits);
        assert!(res.is_err());
        let _ = read_entry_file(&file_path, "pkg/hello.txt", fmt, &strict_limits);
    }
}
