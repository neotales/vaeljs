//! Deterministic property and fuzz tests for JSONC and `vael.jsonc` manifest parsing.

use vaeljs_manifest::{Manifest, jsonc, normalize_specifier};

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

    fn gen_bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = self.gen_range(max_len + 1);
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push((self.next_u64() & 0xff) as u8);
        }
        out
    }
}

const SEEDS: &[&str] = &[
    "{}",
    "[]",
    "null",
    "true",
    "false",
    "0",
    "-123.456e+78",
    "\u{feff}{\"name\":\"@scope/app\",\"exports\":\"./mod.ts\",}",
    "{\n// line comment\n\"a\": /* block */ [1, 2, 3,],\n}",
    "{\"a\":\"// not comment /* still string */\",\"b\":1e99999}",
    "{\"a\":1,\"a\":2}",
    "/* unclosed comment",
    "{\"\\uD800\":\"bad surrogate\"}",
    "{\"name\":\"@vael/demo\",\"imports\":{\"@std/\":\"jsr:@std/assert@1.0.0/\",\"util\":\"node:util\"}}",
];

const TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ":",
    ",",
    "\"",
    "\\",
    "//",
    "/*",
    "*/",
    "\n",
    "\r\n",
    "\t",
    "\0",
    "\u{feff}",
    "null",
    "true",
    "false",
    "NaN",
    "Infinity",
    "-0",
    "1e999999",
    "\\u0000",
    "\\uD800",
    "\"key\"",
    "\"name\"",
    "\"exports\"",
    "\"imports\"",
    "\"workspaces\"",
];

fn mutate_string(rng: &mut SplitMix64, base: &str) -> String {
    let mut bytes = base.as_bytes().to_vec();
    let ops = 1 + rng.gen_range(5);
    for _ in 0..ops {
        match rng.gen_range(5) {
            0 if !bytes.is_empty() => {
                let idx = rng.gen_range(bytes.len());
                bytes[idx] = (rng.next_u64() & 0xff) as u8;
            }
            1 => {
                let idx = rng.gen_range(bytes.len() + 1);
                let tok = TOKENS[rng.gen_range(TOKENS.len())].as_bytes();
                bytes.splice(idx..idx, tok.iter().copied());
            }
            2 if !bytes.is_empty() => {
                let start = rng.gen_range(bytes.len());
                let end = (start + 1 + rng.gen_range(8)).min(bytes.len());
                bytes.drain(start..end);
            }
            3 => {
                let depth = 1 + rng.gen_range(jsonc::MAX_JSONC_DEPTH + 32);
                let open = if rng.next_u64() & 1 == 0 { b'[' } else { b'{' };
                let close = if open == b'[' { b']' } else { b'}' };
                let mut nested = Vec::with_capacity(depth * 2 + 8);
                if open == b'{' {
                    for i in 0..depth {
                        nested.extend_from_slice(format!("\"k{i}\":").as_bytes());
                    }
                    nested.extend_from_slice(b"1");
                    for _ in 0..depth {
                        nested.push(close);
                    }
                } else {
                    nested.resize(depth, open);
                    nested.push(b'1');
                    nested.resize(depth * 2 + 1, close);
                }
                bytes = nested;
            }
            _ => {
                let raw = rng.gen_bytes(128);
                bytes.extend_from_slice(&raw);
            }
        }
        if bytes.len() > 8192 {
            bytes.truncate(8192);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn check_input(input: &str) {
    if let Ok(parsed) = jsonc::parse(input) {
        let serialized = serde_json::to_string(&parsed).expect("parsed JSONC must serialize");
        let reparsed = jsonc::parse(&serialized).expect("serialized JSONC must reparse");
        assert_eq!(parsed, reparsed, "JSONC round-trip mismatch");
    }

    if let Ok(manifest) = Manifest::parse(input) {
        for (key, spec) in manifest.imports.iter() {
            assert_eq!(manifest.imports.get(key), Some(spec));
            let _ = spec.canonical();
        }
        let _ = manifest.exports.is_some();
    }

    let _ = normalize_specifier(input);
}

#[test]
fn fuzz_jsonc_and_manifest_no_panic_and_roundtrip() {
    let mut rng = SplitMix64::new(0x4a53_4f4e_435f_3031);

    for seed in SEEDS {
        check_input(seed);
    }

    // Explicit depth and size boundary probes.
    let at_limit = format!(
        "{}0{}",
        "[".repeat(jsonc::MAX_JSONC_DEPTH),
        "]".repeat(jsonc::MAX_JSONC_DEPTH)
    );
    assert!(jsonc::parse(&at_limit).is_ok());
    let over_limit = format!(
        "{}0{}",
        "[".repeat(jsonc::MAX_JSONC_DEPTH + 1),
        "]".repeat(jsonc::MAX_JSONC_DEPTH + 1)
    );
    assert!(jsonc::parse(&over_limit).is_err());

    let mut corpus: Vec<String> = SEEDS.iter().map(|s| (*s).to_owned()).collect();
    for i in 0..3_000 {
        let base = &corpus[rng.gen_range(corpus.len())];
        let mutated = mutate_string(&mut rng, base);
        check_input(&mutated);
        if i % 16 == 0 && corpus.len() < 128 && mutated.len() <= 1024 {
            corpus.push(mutated);
        }
    }
}
