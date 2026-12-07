//! Deterministic property and fuzz tests for XML and binary `bplist00` property lists.

use std::collections::BTreeMap;

use vaeljs_std::darwin::plist::{
    MAX_PLIST_BYTES, PlistError, PlistValue, parse_binary_plist, parse_plist, parse_xml_plist,
    to_binary, to_xml,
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
        let upper_u64 = u64::try_from(upper).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % upper_u64).unwrap_or(0)
    }

    fn next_byte(&mut self) -> u8 {
        u8::try_from(self.next_u64() & 0xff).unwrap_or(0)
    }
}

fn build_amplified_dag_bplist() -> Vec<u8> {
    const REPEAT_COUNT: u16 = 512;
    const DATA_LEN: u32 = 128 * 1024;

    let mut bytes = Vec::from(b"bplist00".as_slice());
    let obj0_off = bytes.len() as u32;
    bytes.extend_from_slice(&[0xAF, 0x11]);
    bytes.extend_from_slice(&REPEAT_COUNT.to_be_bytes());
    bytes.resize(bytes.len() + usize::from(REPEAT_COUNT), 0x01);

    let obj1_off = bytes.len() as u32;
    bytes.extend_from_slice(&[0x4F, 0x12]);
    bytes.extend_from_slice(&DATA_LEN.to_be_bytes());
    bytes.resize(bytes.len() + (DATA_LEN as usize), 0x42);

    let offset_table_off = bytes.len() as u64;
    bytes.extend_from_slice(&obj0_off.to_be_bytes());
    bytes.extend_from_slice(&obj1_off.to_be_bytes());

    bytes.extend_from_slice(&[0u8; 6]);
    bytes.push(4);
    bytes.push(1);
    bytes.extend_from_slice(&2u64.to_be_bytes());
    bytes.extend_from_slice(&0u64.to_be_bytes());
    bytes.extend_from_slice(&offset_table_off.to_be_bytes());
    bytes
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
                let end = (start + 1 + rng.gen_range(24)).min(out.len());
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
fn fuzz_darwin_plist_and_dag_amplification_no_panic() {
    let mut dict = BTreeMap::new();
    dict.insert(
        "Label".to_owned(),
        PlistValue::String("com.vael.fuzz 🚀".to_owned()),
    );
    dict.insert("Count".to_owned(), PlistValue::Integer(-42));
    dict.insert("Ratio".to_owned(), PlistValue::Real(2.5));
    dict.insert("Enabled".to_owned(), PlistValue::Boolean(true));
    dict.insert("Blob".to_owned(), PlistValue::Data(vec![1, 2, 3, 255]));
    dict.insert("When".to_owned(), PlistValue::Date(737_294_400.0));
    dict.insert(
        "Items".to_owned(),
        PlistValue::Array(vec![
            PlistValue::String("alpha & <beta>".to_owned()),
            PlistValue::Boolean(false),
        ]),
    );
    let sample = PlistValue::Dict(dict);

    let xml_seed = to_xml(&sample).expect("to_xml");
    let bin_seed = to_binary(&sample).expect("to_binary");
    assert_eq!(parse_plist(xml_seed.as_bytes()).expect("xml"), sample);
    assert_eq!(parse_plist(&bin_seed).expect("bplist"), sample);

    // Fail-closed shared-object DAG heap amplification regression check.
    let dag_bomb = build_amplified_dag_bplist();
    assert!(dag_bomb.len() < MAX_PLIST_BYTES);
    assert!(matches!(
        parse_plist(&dag_bomb),
        Err(PlistError::LimitExceeded(_))
    ));

    // Cyclic bplist00 seed.
    let mut cyclic = Vec::from(b"bplist00".as_slice());
    cyclic.extend_from_slice(&[0xA1, 0x00, 8u8]);
    cyclic.extend_from_slice(&[0u8; 6]);
    cyclic.push(1);
    cyclic.push(1);
    cyclic.extend_from_slice(&1u64.to_be_bytes());
    cyclic.extend_from_slice(&0u64.to_be_bytes());
    cyclic.extend_from_slice(&10u64.to_be_bytes());

    let seeds = [
        xml_seed.into_bytes(),
        bin_seed,
        cyclic,
        b"bplist00".to_vec(),
        b"<plist version=\"1.0\"><dict><key>k</key><data>AAAA</data></dict></plist>".to_vec(),
    ];

    let mut rng = SplitMix64::new(0x504c_4953_545f_3039);
    for _ in 0..2_500 {
        let base = &seeds[rng.gen_range(seeds.len())];
        let mutated = mutate_bytes(&mut rng, base);

        if let Ok(val) = parse_plist(&mutated) {
            let _ = to_xml(&val);
            let _ = to_binary(&val);
        }
        let _ = parse_binary_plist(&mutated);
        if let Ok(text) = std::str::from_utf8(&mutated) {
            let _ = parse_xml_plist(text);
        }
    }
}
