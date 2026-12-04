//! Deterministic property and fuzz tests for crypto envelopes, ciphers, KDFs, hashes, and Shamir sharing.

use vaeljs_std::crypto::blake::{blake2b, blake2s, blake3_derive_key, blake3_hash, blake3_keyed};
use vaeljs_std::crypto::cipher::{SymmetricAlgorithm, cipher_decrypt, cipher_encrypt};
use vaeljs_std::crypto::envelope::{CryptoLimits, decrypt, encrypt};
use vaeljs_std::crypto::hash::HashAlgorithm;
use vaeljs_std::crypto::hkdf::hkdf;
use vaeljs_std::crypto::password::{bcrypt_hash, bcrypt_verify, is_valid_bcrypt_hash};
use vaeljs_std::crypto::scrypt::scrypt_derive;
use vaeljs_std::crypto::shamir::{ShamirShare, parse_split_payload, shamir_combine, shamir_split};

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

    fn gen_bytes(&mut self, len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push((self.next_u64() & 0xff) as u8);
        }
        out
    }
}

fn mutate_bytes(rng: &mut SplitMix64, base: &[u8], max_len: usize) -> Vec<u8> {
    let mut out = base.to_vec();
    let ops = 1 + rng.gen_range(4);
    for _ in 0..ops {
        match rng.gen_range(4) {
            0 if !out.is_empty() => {
                let idx = rng.gen_range(out.len());
                out[idx] ^= 1u8 << rng.gen_range(8);
            }
            1 if !out.is_empty() => {
                let new_len = rng.gen_range(out.len());
                out.truncate(new_len);
            }
            2 => {
                let extra_len = rng.gen_range(32);
                let extra = rng.gen_bytes(extra_len);
                out.extend_from_slice(&extra);
            }
            _ if !out.is_empty() => {
                let idx = rng.gen_range(out.len());
                out[idx] = (rng.next_u64() & 0xff) as u8;
            }
            _ => {}
        }
        if out.len() > max_len {
            out.truncate(max_len);
        }
    }
    out
}

#[test]
fn fuzz_crypto_envelopes_and_primitives_no_panic_no_tag_bypass() {
    let mut rng = SplitMix64::new(0x4352_5950_544f_3039);
    let key = [0x42u8; 32];
    let aad = b"vael-fuzz-aad";
    let limits = CryptoLimits::default();

    let valid_env = encrypt(&key, b"sensitive payload".to_vec(), aad, limits).expect("encrypt");
    assert_eq!(
        decrypt(&key, valid_env.clone(), aad, limits).expect("decrypt"),
        b"sensitive payload"
    );

    // Every single-bit flip across the entire NEO1 envelope must fail authentication or format.
    for byte_idx in 0..valid_env.len() {
        let mut tampered = valid_env.clone();
        tampered[byte_idx] ^= 1 << (byte_idx % 8);
        assert!(
            decrypt(&key, tampered, aad, limits).is_err(),
            "tampered envelope byte {byte_idx} bypassed authentication"
        );
    }

    let gcm_iv = [0x11u8; 12];
    let valid_gcm = cipher_encrypt(
        SymmetricAlgorithm::Aes256Gcm,
        &key,
        &gcm_iv,
        Some(aad),
        false,
        b"gcm payload",
    )
    .expect("gcm encrypt");
    let valid_tag = valid_gcm.tag.expect("gcm tag");

    let valid_shares = shamir_split(b"shamir-secret-fuzz", 2, 3).expect("shamir split");
    let valid_bcrypt = bcrypt_hash(b"hunter2", 4).expect("bcrypt hash");

    let hash_algs = [
        HashAlgorithm::Sha256,
        HashAlgorithm::Sha384,
        HashAlgorithm::Sha512,
    ];
    let sym_algs = [
        SymmetricAlgorithm::Aes128Gcm,
        SymmetricAlgorithm::Aes192Gcm,
        SymmetricAlgorithm::Aes256Gcm,
        SymmetricAlgorithm::Aes128Cbc,
        SymmetricAlgorithm::Aes192Cbc,
        SymmetricAlgorithm::Aes256Cbc,
    ];

    for i in 0..2_500 {
        let env_mut = mutate_bytes(&mut rng, &valid_env, 1024);
        if env_mut != valid_env {
            assert!(
                decrypt(&key, env_mut.clone(), aad, limits).is_err(),
                "mutated envelope bypassed authentication"
            );
        }
        let rand_len = rng.gen_range(256);
        let rand_buf = rng.gen_bytes(rand_len);
        let _ = decrypt(&key, rand_buf.clone(), aad, limits);

        // Tampered GCM tag / ciphertext must fail closed.
        let mut bad_tag = valid_tag;
        bad_tag[i % bad_tag.len()] ^= 0x80;
        assert!(
            cipher_decrypt(
                SymmetricAlgorithm::Aes256Gcm,
                &key,
                &gcm_iv,
                Some(aad),
                Some(&bad_tag),
                false,
                &valid_gcm.ciphertext,
            )
            .is_err()
        );

        let sym_alg = sym_algs[i % sym_algs.len()];
        let sym_key_len = rng.gen_range(40);
        let sym_key = rng.gen_bytes(sym_key_len);
        let sym_iv_len = rng.gen_range(24);
        let sym_iv = rng.gen_bytes(sym_iv_len);
        let sym_tag = if i % 2 == 0 {
            let tag_len = rng.gen_range(24);
            Some(rng.gen_bytes(tag_len))
        } else {
            None
        };
        let _ = cipher_decrypt(
            sym_alg,
            &sym_key,
            &sym_iv,
            Some(&rand_buf),
            sym_tag.as_deref(),
            i % 3 == 0,
            &rand_buf,
        );

        // Shamir combine & packed split payload parsing.
        let _ = parse_split_payload(&rand_buf);
        let share_a = ShamirShare::new(
            (rng.next_u64() & 0xff) as u8,
            mutate_bytes(&mut rng, valid_shares[0].value(), 128),
        );
        let share_b_len = rng.gen_range(128);
        let share_b = ShamirShare::new((rng.next_u64() & 0xff) as u8, rng.gen_bytes(share_b_len));
        let _ = shamir_combine(&[share_a, share_b]);

        // BLAKE3 / BLAKE2b / BLAKE2s with arbitrary key and output lengths.
        let out_len = rng.gen_range(128);
        let opt_key = if i % 2 == 0 {
            Some(sym_key.as_slice())
        } else {
            None
        };
        let _ = blake3_hash(&rand_buf, out_len);
        let _ = blake3_keyed(&sym_key, &rand_buf, out_len);
        let _ = blake3_derive_key(&String::from_utf8_lossy(&sym_key), &rand_buf, out_len);
        let _ = blake2b(&rand_buf, opt_key, out_len);
        let _ = blake2s(&rand_buf, opt_key, out_len);

        // HKDF with bounded lengths and arbitrary inputs (plus occasional max-range probes).
        let hkdf_len = if i % 250 == 0 {
            rng.gen_range(20_000)
        } else {
            rng.gen_range(256)
        };
        let _ = hkdf(
            hash_algs[i % hash_algs.len()],
            &rand_buf,
            &sym_key,
            &sym_iv,
            hkdf_len,
        );

        // bcrypt hash string validation (fast); full verify on a bounded slice.
        let hash_mut =
            String::from_utf8_lossy(&mutate_bytes(&mut rng, valid_bcrypt.as_bytes(), 128))
                .into_owned();
        let _ = is_valid_bcrypt_hash(&hash_mut);
        if i < 8 {
            let _ = bcrypt_verify(&rand_buf, &hash_mut);
        }

        // scrypt with small N and extreme invalid parameters (fast).
        if i < 64 {
            let log_n = match i % 4 {
                0 => 0,
                1 => 31,
                2 => 255,
                _ => 1 + (rng.next_u64() % 5) as u8,
            };
            let r = (rng.next_u64() % 4) as u32;
            let p = (rng.next_u64() % 4) as u32;
            let _ = scrypt_derive(&rand_buf, &sym_key, rng.gen_range(128), log_n, r, p, None);
        }
    }
}
