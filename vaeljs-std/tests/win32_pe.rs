use std::path::Path;

use vaeljs_std::win32::Win32Error;
use vaeljs_std::win32::pe::{
    VerifySignatureOptions, is_available, parse_pe_version, read_version_info, verify_signature,
};

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_utf16z(buf: &mut Vec<u8>, s: &str) {
    for u in s.encode_utf16() {
        push_u16(buf, u);
    }
    push_u16(buf, 0);
}

fn pad4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

fn build_version_node(
    key: &str,
    w_type: u16,
    w_value_len: u16,
    value: &[u8],
    children: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::new();
    push_u16(&mut buf, 0);
    push_u16(&mut buf, w_value_len);
    push_u16(&mut buf, w_type);
    push_utf16z(&mut buf, key);
    pad4(&mut buf);
    buf.extend_from_slice(value);
    if !value.is_empty() {
        pad4(&mut buf);
    }
    buf.extend_from_slice(children);
    let len = u16::try_from(buf.len()).expect("fits u16");
    buf[0..2].copy_from_slice(&len.to_le_bytes());
    buf
}

fn build_test_pe64() -> Vec<u8> {
    let mut val = Vec::new();
    push_utf16z(&mut val, "1.2.3.4");
    let units = u16::try_from("1.2.3.4".encode_utf16().count() + 1).expect("units");
    let entry = build_version_node("ProductVersion", 1, units, &val, &[]);
    let table = build_version_node("040904B0", 1, 0, &[], &entry);
    let sfi = build_version_node("StringFileInfo", 1, 0, &[], &table);

    let mut ffi = Vec::new();
    push_u32(&mut ffi, 0xFEEF_04BD);
    push_u32(&mut ffi, 0x0001_0000);
    push_u32(&mut ffi, (1 << 16) | 2);
    push_u32(&mut ffi, (3 << 16) | 4);
    push_u32(&mut ffi, (1 << 16) | 2);
    push_u32(&mut ffi, (3 << 16) | 4);
    ffi.resize(52, 0);
    let version_blob = build_version_node("VS_VERSION_INFO", 0, 52, &ffi, &sfi);

    let mut img = vec![0u8; 0x200];
    img[0..2].copy_from_slice(&0x5A4Du16.to_le_bytes());
    let e_lfanew = 0x80usize;
    img[0x3C..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
    img[e_lfanew..e_lfanew + 4].copy_from_slice(&0x0000_4550u32.to_le_bytes());

    let coff = e_lfanew + 4;
    img[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
    img[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes());
    let opt_size = 240u16;
    img[coff + 16..coff + 18].copy_from_slice(&opt_size.to_le_bytes());

    let opt = coff + 20;
    img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
    img[opt + 68..opt + 70].copy_from_slice(&3u16.to_le_bytes());
    img[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());

    let rsrc_rva = 0x2000u32;
    let rsrc_raw = 0x400usize;
    let dir_off = opt + 112 + 2 * 8;
    img[dir_off..dir_off + 4].copy_from_slice(&rsrc_rva.to_le_bytes());

    let mut rsrc = Vec::new();
    rsrc.extend_from_slice(&[0u8; 12]);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 1);
    push_u32(&mut rsrc, 16);
    push_u32(&mut rsrc, 0x8000_0000 | 0x18);

    rsrc.extend_from_slice(&[0u8; 12]);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 1);
    push_u32(&mut rsrc, 1);
    push_u32(&mut rsrc, 0x8000_0000 | 0x30);

    rsrc.extend_from_slice(&[0u8; 12]);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 1);
    push_u32(&mut rsrc, 0x0409);
    push_u32(&mut rsrc, 0x48);

    push_u32(&mut rsrc, rsrc_rva + 0x60);
    push_u32(&mut rsrc, version_blob.len() as u32);
    push_u32(&mut rsrc, 0);
    push_u32(&mut rsrc, 0);
    rsrc.resize(0x60, 0);
    rsrc.extend_from_slice(&version_blob);

    img[dir_off + 4..dir_off + 8].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());

    let sec = opt + opt_size as usize;
    img.resize(rsrc_raw.max(sec + 40), 0);
    img[sec..sec + 5].copy_from_slice(b".rsrc");
    img[sec + 8..sec + 12].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
    img[sec + 12..sec + 16].copy_from_slice(&rsrc_rva.to_le_bytes());
    img[sec + 16..sec + 20].copy_from_slice(&(rsrc.len() as u32).to_le_bytes());
    img[sec + 20..sec + 24].copy_from_slice(&(rsrc_raw as u32).to_le_bytes());

    img.resize(rsrc_raw + rsrc.len(), 0);
    img[rsrc_raw..rsrc_raw + rsrc.len()].copy_from_slice(&rsrc);
    img
}

#[test]
fn read_version_info_from_disk_and_parse_pe() {
    assert_eq!(is_available(), cfg!(target_os = "windows"));
    let dir = tempfile::tempdir().expect("tempdir");
    let exe_path = dir.path().join("sample.exe");
    let bytes = build_test_pe64();
    std::fs::write(&exe_path, &bytes).expect("write pe");

    let from_mem = parse_pe_version(&bytes).expect("parse_pe_version");
    let from_disk = read_version_info(&exe_path).expect("read_version_info");
    assert_eq!(from_mem, from_disk);
    assert_eq!(from_disk.machine_arch, "amd64");
    assert_eq!(
        from_disk.strings.get("ProductVersion").map(String::as_str),
        Some("1.2.3.4")
    );
    assert_eq!(
        from_disk.fixed.expect("ffi").file_version_string(),
        "1.2.3.4"
    );
}

#[test]
fn read_version_info_validates_paths_and_errors() {
    let err = read_version_info(Path::new("")).unwrap_err();
    assert_eq!(err.code_str(), "VAEL_WIN32_INVALID_ARGUMENT");

    let nul_err = read_version_info(Path::new("bad\0.exe")).unwrap_err();
    assert_eq!(nul_err.code_str(), "VAEL_WIN32_INVALID_ARGUMENT");

    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("missing.exe");
    let not_found = read_version_info(&missing).unwrap_err();
    assert_eq!(not_found, Win32Error::NotFound);
    assert_eq!(not_found.code_str(), "VAEL_WIN32_NOT_FOUND");
}

#[test]
fn verify_signature_checks_platform_and_path() {
    let bad = verify_signature(Path::new(""), VerifySignatureOptions::default()).unwrap_err();
    assert_eq!(bad.code_str(), "VAEL_WIN32_INVALID_ARGUMENT");

    #[cfg(not(target_os = "windows"))]
    {
        let err = verify_signature(
            Path::new("C:\\Windows\\notepad.exe"),
            VerifySignatureOptions::default(),
        )
        .unwrap_err();
        assert_eq!(err, Win32Error::UnsupportedPlatform);
        assert_eq!(err.code_str(), "VAEL_UNSUPPORTED_PLATFORM");
    }
}
