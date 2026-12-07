//! Deterministic property and fuzz tests for the pure-Rust PE `VS_VERSIONINFO` parser.

use vaeljs_std::win32::pe::parse_pe_version;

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
        let upper_u64 = u64::try_from(upper).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % upper_u64).unwrap_or(0)
    }

    fn next_byte(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
    }
}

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

fn build_seed_pe64() -> Vec<u8> {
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

fn mutate_bytes(rng: &mut SplitMix64, base: &[u8]) -> Vec<u8> {
    let mut out = base.to_vec();
    let ops = 1 + rng.gen_range(6);
    for _ in 0..ops {
        match rng.gen_range(4) {
            0 if !out.is_empty() => {
                let idx = rng.gen_range(out.len());
                out[idx] = rng.next_byte();
            }
            1 if !out.is_empty() => {
                let idx = rng.gen_range(out.len());
                let xor = 1u8 << rng.gen_range(8);
                out[idx] ^= xor;
            }
            2 if out.len() > 2 => {
                let start = rng.gen_range(out.len());
                let end = (start + 1 + rng.gen_range(32)).min(out.len());
                out.drain(start..end);
            }
            _ => {
                let idx = rng.gen_range(out.len() + 1);
                let chunk: Vec<u8> = (0..1 + rng.gen_range(16))
                    .map(|_| rng.next_byte())
                    .collect();
                out.splice(idx..idx, chunk);
            }
        }
        if out.len() > 4096 {
            out.truncate(4096);
        }
    }
    out
}

#[test]
fn fuzz_win32_pe_version_no_panic() {
    let valid_pe = build_seed_pe64();
    let parsed = parse_pe_version(&valid_pe).expect("valid seed PE64 must parse");
    assert_eq!(parsed.machine_arch, "amd64");
    assert_eq!(
        parsed.strings.get("ProductVersion").map(String::as_str),
        Some("1.2.3.4")
    );

    let mut bad_lfanew = vec![0u8; 128];
    bad_lfanew[0..2].copy_from_slice(b"MZ");
    bad_lfanew[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());

    let seeds = [Vec::new(), b"MZ".to_vec(), bad_lfanew, valid_pe];

    let mut rng = SplitMix64::new(0x5749_4e33_3250_4501);
    for _ in 0..2_500 {
        let base = &seeds[rng.gen_range(seeds.len())];
        let mutated = mutate_bytes(&mut rng, base);
        let _ = parse_pe_version(&mutated);
    }
}
