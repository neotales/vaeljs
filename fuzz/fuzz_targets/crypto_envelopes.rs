#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_crypto_core::blake::{blake2b, blake2s, blake3_hash};
use vaeljs_crypto_core::cipher::{SymmetricAlgorithm, cipher_decrypt};
use vaeljs_crypto_core::envelope::{CryptoLimits, decrypt};
use vaeljs_crypto_core::hash::HashAlgorithm;
use vaeljs_crypto_core::hkdf::hkdf;
use vaeljs_crypto_core::password::is_valid_bcrypt_hash;
use vaeljs_crypto_core::scrypt::scrypt_derive;
use vaeljs_crypto_core::shamir::parse_split_payload;

fuzz_target!(|data: &[u8]| {
    let key = [0x42u8; 32];
    let _ = decrypt(&key, data.to_vec(), b"aad", CryptoLimits::default());
    let _ = cipher_decrypt(
        SymmetricAlgorithm::Aes256Gcm,
        &key,
        &[0x11u8; 12],
        Some(b"aad"),
        Some(&[0u8; 16]),
        false,
        data,
    );
    let _ = parse_split_payload(data);
    let _ = blake3_hash(data, 32);
    let _ = blake2b(data, None, 32);
    let _ = blake2s(data, None, 32);
    let _ = hkdf(HashAlgorithm::Sha256, data, b"salt", b"info", 32);
    let _ = scrypt_derive(data, b"salt", 32, 4, 1, 1, None);
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = is_valid_bcrypt_hash(s);
    }
});
