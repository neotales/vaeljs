//! Bounded, stateful AES-256-CBC and AES-256-GCM ciphers.
//!
//! Provides [`Encryptor`], [`Decryptor`], [`CipherState`], [`CipherTable`],
//! and [`CipherBudget`] for bounded, buffered cipher execution.
//!
//! * **AES-256-CBC** (`aes-256-cbc`) uses a 32-byte key and 16-byte IV,
//!   supports strict PKCS#7 padding (default) or explicit no-padding
//!   ([`Encryptor::set_auto_padding`]), and is **not authenticated**.
//! * **AES-256-GCM** (`aes-256-gcm`) uses a 32-byte key and 12-byte nonce,
//!   supports associated data (`set_aad`) before any `update` or `finalize`,
//!   and emits/verifies a 16-byte authentication tag (`auth_tag` /
//!   `set_auth_tag`). Never reuse a 12-byte nonce under one key.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit as BlockKeyInit};
use cbc::cipher::BlockModeDecrypt;
use cbc::cipher::BlockModeEncrypt;
use cbc::cipher::KeyIvInit;
use cbc::cipher::block_padding::NoPadding;
use cbc::cipher::block_padding::Pkcs7;
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

/// Constant-time byte equality. The fold and the length comparison both
/// pass through a compiler barrier so the comparison cannot be optimized
/// into an early-exit memcmp on secret tag bytes.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = ((a.len() ^ b.len()) & 0xff) as u8 | (((a.len() ^ b.len()) >> 8) & 0xff) as u8;
    diff = core::hint::black_box(diff);
    let shared = a.len().min(b.len());
    for i in 0..shared {
        diff |= core::hint::black_box(a[i] ^ b[i]);
        diff = core::hint::black_box(diff);
    }
    let mut tail_acc: u8 = 0;
    for &byte in &a[shared..] {
        tail_acc |= core::hint::black_box(byte);
    }
    for &byte in &b[shared..] {
        tail_acc |= core::hint::black_box(byte);
    }
    diff |= core::hint::black_box(tail_acc);
    core::hint::black_box(diff) == 0 && a.len() == b.len()
}

/// Valid AEAD tag lengths per mode: AES-GCM follows SP 800-38D / Node
/// (`{4, 8, 12, 13, 14, 15, 16}`), ChaCha20-Poly1305 is always 16
/// (RFC 8439), and AES-CCM accepts even lengths `{4, 6, ..., 16}`.
pub(crate) fn auth_tag_len_valid(algorithm: SymmetricAlgorithm, tag_len: usize) -> bool {
    if algorithm.is_ccm() {
        (4..=16).contains(&tag_len) && tag_len.is_multiple_of(2)
    } else if matches!(algorithm, SymmetricAlgorithm::ChaCha20Poly1305) {
        tag_len == 16
    } else if algorithm.is_gcm() {
        matches!(tag_len, 4 | 8 | 12..=16)
    } else {
        true
    }
}

/// Largest plaintext length encodable in an RFC 3610 CCM `B_0` block for
/// nonce length `nonce_len` (`ell = 15 - nonce_len`); `None` when the limit
/// is unreachable (`ell >= 8`).
pub(crate) fn ccm_max_plaintext_len(nonce_len: usize) -> Option<u64> {
    let ell = 15usize.saturating_sub(nonce_len);
    if ell >= 8 {
        None
    } else {
        Some(1u64 << (8 * ell))
    }
}

use crate::crypto::envelope::KEY_LEN;
use crate::crypto::envelope::NONCE_LEN;
use crate::crypto::envelope::TAG_LEN;

/// CBC block and IV length in bytes.
pub const CBC_IV_LEN: usize = 16;
/// GCM nonce length in bytes.
pub const GCM_IV_LEN: usize = NONCE_LEN;
/// Largest cumulative cipher input accepted by one cipher object (`1 GiB`).
/// Streaming modes emit output as input arrives, so this bounds total
/// throughput per object rather than resident memory.
pub const MAX_CIPHER_INPUT_BYTES: usize = 1024 * 1024 * 1024;
/// Largest GCM associated-data value accepted by one cipher object.
pub const MAX_CIPHER_AAD_BYTES: usize = 8 * 1024 * 1024;
/// Largest number of cipher objects that may be open at once.
pub const MAX_OPEN_CIPHERS: usize = 64;
/// Largest combined buffered input and associated data across open objects.
pub const MAX_OPEN_CIPHER_BYTES: usize = 64 * 1024 * 1024;

/// Supported general symmetric cipher algorithms for [`cipher_encrypt`] and
/// [`cipher_decrypt`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SymmetricAlgorithm {
    /// AES-128 in GCM mode (16-byte key, variable-length IV, tag in {4, 8, 12..=16}).
    Aes128Gcm,
    /// AES-192 in GCM mode (24-byte key, variable-length IV, tag in {4, 8, 12..=16}).
    Aes192Gcm,
    /// AES-256 in GCM mode (32-byte key, variable-length IV, tag in {4, 8, 12..=16}).
    Aes256Gcm,
    /// AES-128 in CBC mode (16-byte key, 16-byte IV).
    Aes128Cbc,
    /// AES-192 in CBC mode (24-byte key, 16-byte IV).
    Aes192Cbc,
    /// AES-256 in CBC mode (32-byte key, 16-byte IV).
    Aes256Cbc,
    /// AES-128 in CCM mode (16-byte key, 7..=13-byte nonce, even tag 4..=16).
    Aes128Ccm,
    /// AES-192 in CCM mode (24-byte key, 7..=13-byte nonce, even tag 4..=16).
    Aes192Ccm,
    /// AES-256 in CCM mode (32-byte key, 7..=13-byte nonce, even tag 4..=16).
    Aes256Ccm,
    /// AES-128 in CTR mode (16-byte key, 16-byte IV/counter).
    Aes128Ctr,
    /// AES-192 in CTR mode (24-byte key, 16-byte IV/counter).
    Aes192Ctr,
    /// AES-256 in CTR mode (32-byte key, 16-byte IV/counter).
    Aes256Ctr,
    /// AES-128 in CFB128 mode (16-byte key, 16-byte IV).
    Aes128Cfb,
    /// AES-192 in CFB128 mode (24-byte key, 16-byte IV).
    Aes192Cfb,
    /// AES-256 in CFB128 mode (32-byte key, 16-byte IV).
    Aes256Cfb,
    /// AES-128 in OFB mode (16-byte key, 16-byte IV).
    Aes128Ofb,
    /// AES-192 in OFB mode (24-byte key, 16-byte IV).
    Aes192Ofb,
    /// AES-256 in OFB mode (32-byte key, 16-byte IV).
    Aes256Ofb,
    /// AES-128 in ECB mode (16-byte key, IV ignored).
    Aes128Ecb,
    /// AES-192 in ECB mode (24-byte key, IV ignored).
    Aes192Ecb,
    /// AES-256 in ECB mode (32-byte key, IV ignored).
    Aes256Ecb,
    /// ChaCha20-Poly1305 (32-byte key, 12-byte nonce, tag exactly 16 bytes).
    ChaCha20Poly1305,
}

impl SymmetricAlgorithm {
    /// Parses a symmetric algorithm name case-insensitively.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        use SymmetricAlgorithm as S;
        const TABLE: &[(&str, S)] = &[
            ("aes-128-gcm", S::Aes128Gcm),
            ("aes-192-gcm", S::Aes192Gcm),
            ("aes-256-gcm", S::Aes256Gcm),
            ("aes-128-cbc", S::Aes128Cbc),
            ("aes-192-cbc", S::Aes192Cbc),
            ("aes-256-cbc", S::Aes256Cbc),
            ("aes-128-ccm", S::Aes128Ccm),
            ("aes-192-ccm", S::Aes192Ccm),
            ("aes-256-ccm", S::Aes256Ccm),
            ("aes-128-ctr", S::Aes128Ctr),
            ("aes-192-ctr", S::Aes192Ctr),
            ("aes-256-ctr", S::Aes256Ctr),
            ("aes-128-cfb", S::Aes128Cfb),
            ("aes-192-cfb", S::Aes192Cfb),
            ("aes-256-cfb", S::Aes256Cfb),
            ("aes-128-ofb", S::Aes128Ofb),
            ("aes-192-ofb", S::Aes192Ofb),
            ("aes-256-ofb", S::Aes256Ofb),
            ("aes-128-ecb", S::Aes128Ecb),
            ("aes-192-ecb", S::Aes192Ecb),
            ("aes-256-ecb", S::Aes256Ecb),
            ("chacha20-poly1305", S::ChaCha20Poly1305),
        ];
        TABLE
            .iter()
            .find(|(candidate, _)| name.eq_ignore_ascii_case(candidate))
            .map(|(_, algorithm)| *algorithm)
    }

    /// Canonical lowercase algorithm name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Aes128Gcm => "aes-128-gcm",
            Self::Aes192Gcm => "aes-192-gcm",
            Self::Aes256Gcm => "aes-256-gcm",
            Self::Aes128Cbc => "aes-128-cbc",
            Self::Aes192Cbc => "aes-192-cbc",
            Self::Aes256Cbc => "aes-256-cbc",
            Self::Aes128Ccm => "aes-128-ccm",
            Self::Aes192Ccm => "aes-192-ccm",
            Self::Aes256Ccm => "aes-256-ccm",
            Self::Aes128Ctr => "aes-128-ctr",
            Self::Aes192Ctr => "aes-192-ctr",
            Self::Aes256Ctr => "aes-256-ctr",
            Self::Aes128Cfb => "aes-128-cfb",
            Self::Aes192Cfb => "aes-192-cfb",
            Self::Aes256Cfb => "aes-256-cfb",
            Self::Aes128Ofb => "aes-128-ofb",
            Self::Aes192Ofb => "aes-192-ofb",
            Self::Aes256Ofb => "aes-256-ofb",
            Self::Aes128Ecb => "aes-128-ecb",
            Self::Aes192Ecb => "aes-192-ecb",
            Self::Aes256Ecb => "aes-256-ecb",
            Self::ChaCha20Poly1305 => "chacha20-poly1305",
        }
    }

    /// Required key length in bytes.
    #[must_use]
    pub const fn key_len(self) -> usize {
        match self {
            Self::Aes128Gcm
            | Self::Aes128Cbc
            | Self::Aes128Ccm
            | Self::Aes128Ctr
            | Self::Aes128Cfb
            | Self::Aes128Ofb
            | Self::Aes128Ecb => 16,
            Self::Aes192Gcm
            | Self::Aes192Cbc
            | Self::Aes192Ccm
            | Self::Aes192Ctr
            | Self::Aes192Cfb
            | Self::Aes192Ofb
            | Self::Aes192Ecb => 24,
            Self::Aes256Gcm
            | Self::Aes256Cbc
            | Self::Aes256Ccm
            | Self::Aes256Ctr
            | Self::Aes256Cfb
            | Self::Aes256Ofb
            | Self::Aes256Ecb
            | Self::ChaCha20Poly1305 => 32,
        }
    }

    /// Recommended (or exact, for fixed-length modes) IV length in bytes.
    /// Prefer [`Self::iv_valid`] where variable lengths are accepted.
    #[must_use]
    pub const fn iv_len(self) -> usize {
        match self {
            Self::Aes128Gcm | Self::Aes192Gcm | Self::Aes256Gcm => GCM_IV_LEN,
            Self::Aes128Ccm | Self::Aes192Ccm | Self::Aes256Ccm => 12,
            Self::ChaCha20Poly1305 => 12,
            Self::Aes128Ecb | Self::Aes192Ecb | Self::Aes256Ecb => 0,
            _ => CBC_IV_LEN,
        }
    }

    /// Whether `len` is an accepted IV/nonce length for this algorithm.
    /// GCM accepts arbitrary nonce lengths (the J0 derivation hashes
    /// non-12-byte nonces per SP 800-38D); CCM accepts 7..=13; ECB accepts
    /// an absent or ignored 16-byte IV.
    #[must_use]
    pub const fn iv_valid(self, len: usize) -> bool {
        match self {
            Self::Aes128Gcm | Self::Aes192Gcm | Self::Aes256Gcm => len >= 1 && len <= 1024,
            Self::Aes128Ccm | Self::Aes192Ccm | Self::Aes256Ccm => len >= 7 && len <= 13,
            Self::ChaCha20Poly1305 => len == 12,
            Self::Aes128Ecb | Self::Aes192Ecb | Self::Aes256Ecb => len == 0 || len == 16,
            _ => len == CBC_IV_LEN,
        }
    }

    /// Returns `true` when this algorithm is AEAD AES-GCM.
    #[must_use]
    pub const fn is_gcm(self) -> bool {
        matches!(self, Self::Aes128Gcm | Self::Aes192Gcm | Self::Aes256Gcm)
    }

    /// Returns `true` for AEAD modes (GCM, CCM, ChaCha20-Poly1305).
    #[must_use]
    pub const fn is_aead(self) -> bool {
        matches!(
            self,
            Self::Aes128Gcm
                | Self::Aes192Gcm
                | Self::Aes256Gcm
                | Self::Aes128Ccm
                | Self::Aes192Ccm
                | Self::Aes256Ccm
                | Self::ChaCha20Poly1305
        )
    }

    /// Returns `true` for CCM (buffered: lengths enter the MAC header).
    #[must_use]
    pub const fn is_ccm(self) -> bool {
        matches!(self, Self::Aes128Ccm | Self::Aes192Ccm | Self::Aes256Ccm)
    }

    /// Returns `true` for block modes where PKCS#7 auto-padding applies.
    #[must_use]
    pub const fn allows_padding(self) -> bool {
        matches!(
            self,
            Self::Aes128Cbc
                | Self::Aes192Cbc
                | Self::Aes256Cbc
                | Self::Aes128Ecb
                | Self::Aes192Ecb
                | Self::Aes256Ecb
        )
    }
}

enum AesBlockCipher {
    Aes128(aes::Aes128),
    Aes192(aes::Aes192),
    Aes256(aes::Aes256),
}

impl AesBlockCipher {
    fn new(key: &[u8]) -> Result<Self, CipherError> {
        match key.len() {
            16 => aes::Aes128::new_from_slice(key)
                .map(Self::Aes128)
                .map_err(|_| CipherError::new(CipherErrorCode::Key)),
            24 => aes::Aes192::new_from_slice(key)
                .map(Self::Aes192)
                .map_err(|_| CipherError::new(CipherErrorCode::Key)),
            32 => aes::Aes256::new_from_slice(key)
                .map(Self::Aes256)
                .map_err(|_| CipherError::new(CipherErrorCode::Key)),
            _ => Err(CipherError::new(CipherErrorCode::Key)),
        }
    }

    fn encrypt_block(&self, block: &mut [u8; 16]) {
        let mut target = Array::from(*block);
        match self {
            Self::Aes128(cipher) => cipher.encrypt_block(&mut target),
            Self::Aes192(cipher) => cipher.encrypt_block(&mut target),
            Self::Aes256(cipher) => cipher.encrypt_block(&mut target),
        }
        block.copy_from_slice(&target);
    }

    fn decrypt_block(&self, block: &mut [u8; 16]) {
        let mut target = Array::from(*block);
        match self {
            Self::Aes128(cipher) => cipher.decrypt_block(&mut target),
            Self::Aes192(cipher) => cipher.decrypt_block(&mut target),
            Self::Aes256(cipher) => cipher.decrypt_block(&mut target),
        }
        block.copy_from_slice(&target);
    }
}

/// GHASH multiplication in GF(2^128) per SP 800-38D Algorithm 1, with the
/// blocks held as big-endian `u128` values.
fn gf128_mul(x: u128, y: u128) -> u128 {
    // Branchless constant-time form: selection masks are derived from the
    // secret bits instead of branching on them, and the loop always runs
    // the full 128 iterations.
    let mut z: u128 = 0;
    let mut v = y;
    for i in 0..128 {
        let bit = (x >> (127 - i)) & 1;
        let mask = 0u128.wrapping_sub(bit);
        z ^= v & mask;
        let lsb_mask = 0u128.wrapping_sub(v & 1);
        v = (v >> 1) ^ (0xe100_0000_0000_0000_0000_0000_0000_0000u128 & lsb_mask);
    }
    z
}

struct Ghash {
    h: u128,
    y: u128,
}

impl Drop for Ghash {
    fn drop(&mut self) {
        self.h.zeroize();
        self.y.zeroize();
    }
}

impl Ghash {
    fn new(h: u128) -> Self {
        Self { h, y: 0 }
    }

    fn update_block(&mut self, block: &[u8; 16]) {
        self.y = gf128_mul(self.y ^ u128::from_be_bytes(*block), self.h);
    }

    fn update_padded(&mut self, mut data: &[u8]) {
        while data.len() >= 16 {
            let block: &[u8; 16] = data[..16].try_into().unwrap_or_else(|_| unreachable!());
            self.update_block(block);
            data = &data[16..];
        }
        if !data.is_empty() {
            let mut block = [0u8; 16];
            block[..data.len()].copy_from_slice(data);
            self.update_block(&block);
        }
    }

    fn update_lengths(&mut self, aad_len: u64, ct_len: u64) {
        let mut block = [0u8; 16];
        block[..8].copy_from_slice(&(aad_len.wrapping_mul(8)).to_be_bytes());
        block[8..].copy_from_slice(&(ct_len.wrapping_mul(8)).to_be_bytes());
        self.update_block(&block);
    }
}

fn inc32(value: u128) -> u128 {
    let low = (value as u32).wrapping_add(1);
    (value & !0xffff_ffffu128) | u128::from(low)
}

/// Streaming AES-GCM core with arbitrary nonce lengths and truncated tags.
/// Authentication is verified at [`Self::finish_tag`] comparison time by the
/// caller; decryption emits plaintext incrementally (matching Node's
/// `Decipheriv` streaming semantics, where the caller must check `final()`).
struct GcmCore {
    cipher: AesBlockCipher,
    j0: [u8; 16],
    counter: u128,
    ghash: Ghash,
    ct_buf: Vec<u8>,
    ks_buf: [u8; 16],
    ks_pos: usize,
    aad_len: u64,
    ct_len: u64,
    processed: u64,
}

impl Drop for GcmCore {
    fn drop(&mut self) {
        self.j0.zeroize();
        self.counter.zeroize();
        self.ct_buf.zeroize();
        self.ks_buf.zeroize();
    }
}

impl GcmCore {
    fn new(key: &[u8], nonce: &[u8], aad: &[u8]) -> Result<Self, CipherError> {
        let cipher = AesBlockCipher::new(key)?;
        let mut h_block = [0u8; 16];
        cipher.encrypt_block(&mut h_block);
        let h = u128::from_be_bytes(h_block);
        let j0: [u8; 16] = if nonce.len() == 12 {
            let mut block = [0u8; 16];
            block[..12].copy_from_slice(nonce);
            block[15] = 1;
            block
        } else {
            let mut ghash = Ghash::new(h);
            ghash.update_padded(nonce);
            let mut len_block = [0u8; 16];
            len_block[8..].copy_from_slice(&((nonce.len() as u64).wrapping_mul(8)).to_be_bytes());
            ghash.update_block(&len_block);
            ghash.y.to_be_bytes()
        };
        let mut ghash = Ghash::new(h);
        ghash.update_padded(aad);
        Ok(Self {
            cipher,
            j0,
            counter: inc32(u128::from_be_bytes(j0)),
            ghash,
            ct_buf: Vec::new(),
            ks_buf: [0u8; 16],
            ks_pos: 16,
            aad_len: aad.len() as u64,
            ct_len: 0,
            processed: 0,
        })
    }

    fn feed_ct(&mut self, mut data: &[u8]) {
        self.ct_len = self.ct_len.wrapping_add(data.len() as u64);
        if !self.ct_buf.is_empty() {
            let need = 16 - self.ct_buf.len();
            let take = need.min(data.len());
            self.ct_buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.ct_buf.len() == 16 {
                let block: [u8; 16] = self.ct_buf[..16].try_into().unwrap_or_default();
                self.ghash.update_block(&block);
                self.ct_buf.clear();
            }
        }
        let full = data.len() & !15;
        for chunk in data[..full].as_chunks::<16>().0 {
            let block: &[u8; 16] = chunk;
            self.ghash.update_block(block);
        }
        self.ct_buf.extend_from_slice(&data[full..]);
    }

    fn xor(&mut self, data: &[u8]) -> Result<Vec<u8>, CipherError> {
        // SP 800-38D ceiling: with a 32-bit counter field the ciphertext
        // must never exceed 2^36 - 32 bytes, so inc32 can never wrap onto
        // J_0 and reuse its keystream block.
        let next = self
            .processed
            .checked_add(data.len() as u64)
            .ok_or_else(|| CipherError::new(CipherErrorCode::Limit))?;
        if next > (1u64 << 36) - 32 {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        self.processed = next;
        let mut out = Vec::with_capacity(data.len());
        for &byte in data {
            if self.ks_pos == 16 {
                self.ks_buf = self.counter.to_be_bytes();
                self.cipher.encrypt_block(&mut self.ks_buf);
                self.counter = inc32(self.counter);
                self.ks_pos = 0;
            }
            out.push(byte ^ self.ks_buf[self.ks_pos]);
            self.ks_pos += 1;
        }
        Ok(out)
    }

    fn process(&mut self, data: &[u8], encrypt: bool) -> Result<Vec<u8>, CipherError> {
        if encrypt {
            let ciphertext = self.xor(data)?;
            self.feed_ct(&ciphertext);
            Ok(ciphertext)
        } else {
            self.feed_ct(data);
            self.xor(data)
        }
    }

    fn finish_tag(&mut self) -> [u8; 16] {
        if !self.ct_buf.is_empty() {
            let mut block = [0u8; 16];
            block[..self.ct_buf.len()].copy_from_slice(&self.ct_buf);
            self.ghash.update_block(&block);
            self.ct_buf.clear();
        }
        self.ghash.update_lengths(self.aad_len, self.ct_len);
        let mut e_j0 = self.j0;
        self.cipher.encrypt_block(&mut e_j0);
        let tag = self.ghash.y ^ u128::from_be_bytes(e_j0);
        tag.to_be_bytes()
    }
}

fn chacha20_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
    for i in 0..8 {
        state[4 + i] =
            u32::from_le_bytes([key[i * 4], key[i * 4 + 1], key[i * 4 + 2], key[i * 4 + 3]]);
    }
    state[12] = counter;
    for i in 0..3 {
        state[13 + i] = u32::from_le_bytes([
            nonce[i * 4],
            nonce[i * 4 + 1],
            nonce[i * 4 + 2],
            nonce[i * 4 + 3],
        ]);
    }
    let initial = state;
    fn quarter(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        state[a] = state[a].wrapping_add(state[b]);
        state[d] ^= state[a];
        state[d] = state[d].rotate_left(16);
        state[c] = state[c].wrapping_add(state[d]);
        state[b] ^= state[c];
        state[b] = state[b].rotate_left(12);
        state[a] = state[a].wrapping_add(state[b]);
        state[d] ^= state[a];
        state[d] = state[d].rotate_left(8);
        state[c] = state[c].wrapping_add(state[d]);
        state[b] ^= state[c];
        state[b] = state[b].rotate_left(7);
    }
    for _ in 0..10 {
        quarter(&mut state, 0, 4, 8, 12);
        quarter(&mut state, 1, 5, 9, 13);
        quarter(&mut state, 2, 6, 10, 14);
        quarter(&mut state, 3, 7, 11, 15);
        quarter(&mut state, 0, 5, 10, 15);
        quarter(&mut state, 1, 6, 11, 12);
        quarter(&mut state, 2, 7, 8, 13);
        quarter(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = state[i].wrapping_add(initial[i]);
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

const POLY_P: [u64; 3] = [0xffff_ffff_ffff_fffb, 0xffff_ffff_ffff_ffff, 3];

fn poly_add(a: [u64; 3], b: [u64; 3]) -> [u64; 3] {
    let mut out = [0u64; 3];
    let mut carry = 0u128;
    for ((out_limb, a_limb), b_limb) in out.iter_mut().zip(a.iter()).zip(b.iter()) {
        let cur = u128::from(*a_limb) + u128::from(*b_limb) + carry;
        *out_limb = cur as u64;
        carry = cur >> 64;
    }
    out
}

fn poly_mul_mod(a: [u64; 3], b: [u64; 2]) -> [u64; 3] {
    // Constant-time modulo 2^130 - 5 multiplication: carry propagation runs
    // a fixed number of limbs for every input and the reduction performs a
    // fixed number of folds, so neither loop counts nor branches depend on
    // secret accumulator/r values.
    let mut out = [0u64; 5];
    for (i, &a_limb) in a.iter().enumerate() {
        let mut carry: u128 = 0;
        for (j, &b_limb) in b.iter().enumerate() {
            let idx = i + j;
            let cur = u128::from(out[idx]) + u128::from(a_limb) * u128::from(b_limb) + carry;
            out[idx] = cur as u64;
            carry = cur >> 64;
        }
        // Propagate the residual carry through the remaining limbs without
        // a data-dependent loop condition (the limb range depends only on
        // the public loop index `i`).
        let mut idx = i + 2;
        while idx < 5 {
            let cur = u128::from(out[idx]) + carry;
            out[idx] = cur as u64;
            carry = cur >> 64;
            idx += 1;
        }
    }
    // Reduce modulo 2^130 - 5 by folding the high part (hi * 5). Four fixed
    // folds always suffice: the first fold yields a value < 2^130 + 5*2^124,
    // the second < 2^130 + 40, and later folds only shrink any residual
    // high bits toward the fully reduced range; two branchless conditional
    // subtractions of P finish the reduction.
    let mut value = out;
    for _ in 0..4 {
        let lo = [value[0], value[1], value[2] & 3];
        let hi = [
            (value[2] >> 2) | (value[3] << 62),
            (value[3] >> 2) | (value[4] << 62),
            value[4] >> 2,
        ];
        let mut result = [0u64; 4];
        let mut carry: u128 = 0;
        for i in 0..3 {
            let cur = u128::from(lo[i]) + u128::from(hi[i]) * 5 + carry;
            result[i] = cur as u64;
            carry = cur >> 64;
        }
        result[3] = carry as u64;
        value = [result[0], result[1], result[2], result[3], 0];
    }
    let reduced = [value[0], value[1], value[2]];
    poly_sub_if_ge(poly_sub_if_ge(reduced))
}

fn poly_sub_if_ge(value: [u64; 3]) -> [u64; 3] {
    // Branchless conditional subtraction: compute value - P and the final
    // borrow, then select with a mask derived from the borrow.
    let mut diff = [0u64; 3];
    let mut borrow: u128 = 0;
    for i in 0..3 {
        let subtrahend = u128::from(POLY_P[i]) + borrow;
        diff[i] = value[i].wrapping_sub(subtrahend as u64);
        borrow = u128::from(u128::from(value[i]) < subtrahend);
    }
    let ge = 1u64.wrapping_sub(borrow as u64);
    let mask = 0u64.wrapping_sub(ge);
    let mut out = [0u64; 3];
    for i in 0..3 {
        out[i] = (value[i] & !mask) | (diff[i] & mask);
    }
    out
}

/// Streaming Poly1305 accumulator over the ring modulo 2^130 - 5.
struct Poly1305 {
    r: [u64; 2],
    s: [u8; 16],
    acc: [u64; 3],
    buf: Vec<u8>,
}

impl Drop for Poly1305 {
    fn drop(&mut self) {
        self.r.zeroize();
        self.s.zeroize();
        self.acc.zeroize();
        self.buf.zeroize();
    }
}

impl Poly1305 {
    fn new(key: &[u8; 32]) -> Self {
        let mut r_bytes = [0u8; 16];
        r_bytes.copy_from_slice(&key[..16]);
        const CLAMP: [u8; 16] = [
            0xff, 0xff, 0xff, 0x0f, 0xfc, 0xff, 0xff, 0x0f, 0xfc, 0xff, 0xff, 0x0f, 0xfc, 0xff,
            0xff, 0x0f,
        ];
        for i in 0..16 {
            r_bytes[i] &= CLAMP[i];
        }
        let r_val = u128::from_le_bytes(r_bytes);
        let mut s = [0u8; 16];
        s.copy_from_slice(&key[16..]);
        Self {
            r: [r_val as u64, (r_val >> 64) as u64],
            s,
            acc: [0; 3],
            buf: Vec::new(),
        }
    }

    fn process_block(&mut self, block: &[u8; 16], hibit: bool) {
        let mut m = [0u64; 3];
        for i in 0..2 {
            m[i] = u64::from_le_bytes(block[i * 8..i * 8 + 8].try_into().unwrap_or_default());
        }
        if hibit {
            m[2] = 1;
        }
        let sum = poly_add(self.acc, m);
        self.acc = poly_mul_mod(sum, self.r);
    }

    fn update(&mut self, mut data: &[u8]) {
        if !self.buf.is_empty() {
            let need = 16 - self.buf.len();
            let take = need.min(data.len());
            self.buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.buf.len() == 16 {
                let block: [u8; 16] = self.buf[..16].try_into().unwrap_or_default();
                self.process_block(&block, true);
                self.buf.clear();
            }
        }
        let full = data.len() & !15;
        for chunk in data[..full].as_chunks::<16>().0 {
            let block: &[u8; 16] = chunk;
            self.process_block(block, true);
        }
        self.buf.extend_from_slice(&data[full..]);
    }

    fn finish(&mut self) -> [u8; 16] {
        if !self.buf.is_empty() {
            let mut block = [0u8; 16];
            block[..self.buf.len()].copy_from_slice(&self.buf);
            block[self.buf.len()] = 1;
            self.process_block(&block, false);
        }
        let acc_low = u128::from(self.acc[0]) | (u128::from(self.acc[1]) << 64);
        let s_val = u128::from_le_bytes(self.s);
        let tag = acc_low.wrapping_add(s_val).to_le_bytes();
        self.r.zeroize();
        self.s.zeroize();
        self.acc.zeroize();
        self.buf.zeroize();
        tag
    }
}

/// Streaming ChaCha20-Poly1305 core (RFC 8439 AEAD construction).
struct ChaChaCore {
    key: [u8; 32],
    nonce: [u8; 12],
    counter: u32,
    ks_buf: [u8; 64],
    ks_pos: usize,
    poly: Poly1305,
    aad_len: u64,
    ct_len: u64,
    processed: u64,
}

impl Drop for ChaChaCore {
    fn drop(&mut self) {
        self.key.zeroize();
        self.nonce.zeroize();
        self.ks_buf.zeroize();
    }
}

impl ChaChaCore {
    fn new(key: &[u8], nonce: &[u8], aad: &[u8]) -> Result<Self, CipherError> {
        let key_arr: &[u8; 32] = key
            .try_into()
            .map_err(|_| CipherError::new(CipherErrorCode::Key))?;
        let nonce_arr: &[u8; 12] = nonce
            .try_into()
            .map_err(|_| CipherError::new(CipherErrorCode::Iv))?;
        let poly_key = Zeroizing::new(chacha20_block(key_arr, nonce_arr, 0));
        let mut poly_key32 = Zeroizing::new([0u8; 32]);
        poly_key32[..32].copy_from_slice(&poly_key[..32]);
        let mut poly = Poly1305::new(&poly_key32);
        poly.update(aad);
        let aad_pad = (16 - (aad.len() % 16)) % 16;
        if aad_pad > 0 {
            poly.update(&[0u8; 16][..aad_pad]);
        }
        Ok(Self {
            key: *key_arr,
            nonce: *nonce_arr,
            counter: 1,
            ks_buf: [0u8; 64],
            ks_pos: 64,
            poly,
            aad_len: aad.len() as u64,
            ct_len: 0,
            processed: 0,
        })
    }

    fn xor(&mut self, data: &[u8]) -> Result<Vec<u8>, CipherError> {
        // RFC 8439 ceiling: the 32-bit block counter starts at 1 (block 0
        // is the Poly1305 one-time key), so at most (2^32 - 2) further
        // 64-byte blocks may be produced before the counter would wrap
        // onto block 0 and reuse the Poly1305 key stream.
        let next = self
            .processed
            .checked_add(data.len() as u64)
            .ok_or_else(|| CipherError::new(CipherErrorCode::Limit))?;
        if next > (u64::from(u32::MAX) - 1) * 64 {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        self.processed = next;
        let mut out = Vec::with_capacity(data.len());
        for &byte in data {
            if self.ks_pos == 64 {
                self.ks_buf = chacha20_block(&self.key, &self.nonce, self.counter);
                self.counter = self.counter.wrapping_add(1);
                self.ks_pos = 0;
            }
            out.push(byte ^ self.ks_buf[self.ks_pos]);
            self.ks_pos += 1;
        }
        Ok(out)
    }

    fn process(&mut self, data: &[u8], encrypt: bool) -> Result<Vec<u8>, CipherError> {
        if encrypt {
            let ciphertext = self.xor(data)?;
            self.ct_len = self.ct_len.wrapping_add(data.len() as u64);
            self.poly.update(&ciphertext);
            Ok(ciphertext)
        } else {
            self.ct_len = self.ct_len.wrapping_add(data.len() as u64);
            self.poly.update(data);
            self.xor(data)
        }
    }

    fn finish_tag(mut self) -> [u8; 16] {
        let ct_pad = (16 - (self.ct_len % 16) as usize) % 16;
        if ct_pad > 0 {
            self.poly.update(&[0u8; 16][..ct_pad]);
        }
        let mut lens = [0u8; 16];
        lens[..8].copy_from_slice(&self.aad_len.to_le_bytes());
        lens[8..].copy_from_slice(&self.ct_len.to_le_bytes());
        self.poly.update(&lens);
        self.poly.finish()
    }
}

/// Builds the RFC 3610 `B_0` formatting block for `total` payload bytes.
fn ccm_b0(nonce: &[u8], aad_present: bool, tag_len: usize, total: u64) -> [u8; 16] {
    let ell = 15 - nonce.len();
    let mut b0 = [0u8; 16];
    b0[0] = (u8::from(aad_present) << 6)
        | (((tag_len - 2) / 2) as u8).wrapping_shl(3)
        | ((ell - 1) as u8);
    b0[1..1 + nonce.len()].copy_from_slice(nonce);
    let len_bytes = total.to_be_bytes();
    b0[1 + nonce.len()..16].copy_from_slice(&len_bytes[8 - ell..]);
    b0
}

/// Enforces the RFC 3610 plaintext-length limit for a CCM nonce length.
fn ccm_check_total_len(nonce_len: usize, total: u64) -> Result<(), CipherError> {
    if let Some(limit) = ccm_max_plaintext_len(nonce_len)
        && total >= limit
    {
        return Err(CipherError::new(CipherErrorCode::Limit));
    }
    Ok(())
}

/// Streams `input` through the CCM CBC-MAC staging buffer: full
/// 16-byte blocks are chained immediately, and at most 15 bytes are
/// retained in the fixed-size zeroized `pending` staging array. No
/// variable-size copy of the (possibly large) plaintext is retained.
fn ccm_mac_process(
    cipher: &AesBlockCipher,
    state: &mut [u8; 16],
    pending: &mut [u8; 16],
    pending_len: &mut usize,
    input: &[u8],
) {
    let mut offset = 0usize;
    if *pending_len > 0 {
        let take = (16 - *pending_len).min(input.len());
        pending[*pending_len..*pending_len + take].copy_from_slice(&input[..take]);
        *pending_len += take;
        offset += take;
        if *pending_len == 16 {
            for i in 0..16 {
                state[i] ^= pending[i];
            }
            cipher.encrypt_block(state);
            pending.zeroize();
            *pending_len = 0;
        }
    }
    while input.len() - offset >= 16 {
        let chunk = &input[offset..offset + 16];
        for i in 0..16 {
            state[i] ^= chunk[i];
        }
        cipher.encrypt_block(state);
        offset += 16;
    }
    if offset < input.len() {
        pending[..input.len() - offset].copy_from_slice(&input[offset..]);
        *pending_len = input.len() - offset;
    }
}

/// Zero-pads and chains the staged CCM MAC remainder (if any), then
/// wipes the staging buffer.
fn ccm_mac_finish_segment(
    cipher: &AesBlockCipher,
    state: &mut [u8; 16],
    pending: &mut [u8; 16],
    pending_len: &mut usize,
) {
    if *pending_len > 0 {
        for i in 0..16 {
            state[i] ^= pending[i];
        }
        cipher.encrypt_block(state);
        pending.zeroize();
        *pending_len = 0;
    }
}

/// Streaming AES-CCM encrypt core (single-update semantics matching
/// Node/OpenSSL): the total plaintext length is fixed when the core is
/// created (declared `plaintextLength`, or the length of the single
/// `update` call), ciphertext is emitted from `update`, and `finalize`
/// returns an empty buffer after producing the tag from the CBC-MAC.
struct CcmCore {
    cipher: AesBlockCipher,
    nonce: [u8; 16],
    nonce_len: usize,
    ell: usize,
    mac_state: [u8; 16],
    mac_pending: [u8; 16],
    mac_pending_len: usize,
    counter: u64,
    ks_buf: [u8; 16],
    ks_pos: usize,
    total: u64,
}

impl Drop for CcmCore {
    fn drop(&mut self) {
        self.nonce.zeroize();
        self.mac_state.zeroize();
        self.mac_pending.zeroize();
        self.mac_pending_len = 0;
        self.ks_buf.zeroize();
    }
}

impl CcmCore {
    fn new(
        key: &[u8],
        nonce: &[u8],
        aad: &[u8],
        tag_len: usize,
        total: u64,
    ) -> Result<Self, CipherError> {
        if !(7..=13).contains(&nonce.len()) {
            return Err(CipherError::new(CipherErrorCode::Iv));
        }
        if !auth_tag_len_valid(SymmetricAlgorithm::Aes128Ccm, tag_len) {
            return Err(CipherError::new(CipherErrorCode::Tag));
        }
        ccm_check_total_len(nonce.len(), total)?;
        let cipher = AesBlockCipher::new(key)?;
        let ell = 15 - nonce.len();
        let b0 = ccm_b0(nonce, !aad.is_empty(), tag_len, total);
        let mut mac_state = b0;
        cipher.encrypt_block(&mut mac_state);
        let nonce_buf: [u8; 16] = std::array::from_fn(|i| nonce.get(i).copied().unwrap_or(0));
        let mut core = Self {
            cipher,
            nonce: nonce_buf,
            nonce_len: nonce.len(),
            ell,
            mac_state,
            mac_pending: [0u8; 16],
            mac_pending_len: 0,
            counter: 1,
            ks_buf: [0u8; 16],
            ks_pos: 16,
            total: 0,
        };
        if !aad.is_empty() {
            // RFC 3610 section 2.2 AAD encoding; threshold 0xFF00 = 65280.
            if aad.len() < 65280 {
                let enc = (aad.len() as u16).to_be_bytes();
                core.mac_process(&enc);
            } else if (aad.len() as u64) < (1u64 << 32) {
                let mut enc = [0u8; 6];
                enc[..2].copy_from_slice(&0xfffeu16.to_be_bytes());
                enc[2..6].copy_from_slice(&(aad.len() as u32).to_be_bytes());
                core.mac_process(&enc);
            } else {
                let mut enc = [0u8; 10];
                enc[..2].copy_from_slice(&0xffffu16.to_be_bytes());
                enc[2..10].copy_from_slice(&(aad.len() as u64).to_be_bytes());
                core.mac_process(&enc);
            }
            core.mac_process(aad);
            core.mac_finish_segment();
        }
        Ok(core)
    }

    fn mac_process(&mut self, input: &[u8]) {
        ccm_mac_process(
            &self.cipher,
            &mut self.mac_state,
            &mut self.mac_pending,
            &mut self.mac_pending_len,
            input,
        );
    }

    fn mac_finish_segment(&mut self) {
        ccm_mac_finish_segment(
            &self.cipher,
            &mut self.mac_state,
            &mut self.mac_pending,
            &mut self.mac_pending_len,
        );
    }

    /// MACs and CTR-encrypts `data`, returning the ciphertext chunk.
    fn process_encrypt(&mut self, data: &[u8]) -> Result<Vec<u8>, CipherError> {
        ccm_check_total_len(self.nonce_len, self.total + data.len() as u64)?;
        self.mac_process(data);
        let mut out = Vec::with_capacity(data.len());
        for &byte in data {
            if self.ks_pos == 16 {
                // The counter shares the `ell`-octet length field; refuse
                // to wrap it onto counter block 0 (S_0, the tag mask).
                if self.ell < 8 && self.counter >= (1u64 << (8 * self.ell)) {
                    return Err(CipherError::new(CipherErrorCode::Limit));
                }
                let mut ks =
                    ccm_counter_block(&self.nonce[..self.nonce_len], self.counter, self.ell);
                self.cipher.encrypt_block(&mut ks);
                self.ks_buf = ks;
                ks.zeroize();
                self.counter += 1;
                self.ks_pos = 0;
            }
            out.push(byte ^ self.ks_buf[self.ks_pos]);
            self.ks_pos += 1;
        }
        self.total += data.len() as u64;
        Ok(out)
    }

    /// Finishes the data segment and returns the full 16-byte tag.
    fn finish_tag(mut self, tag_len: usize) -> [u8; 16] {
        self.mac_finish_segment();
        let mut counter0 = ccm_counter_block(&self.nonce[..self.nonce_len], 0, self.ell);
        self.cipher.encrypt_block(&mut counter0);
        let mut tag = [0u8; 16];
        for i in 0..16 {
            tag[i] = self.mac_state[i] ^ counter0[i];
        }
        counter0.zeroize();
        let _ = tag_len;
        self.mac_state.zeroize();
        self.ks_buf.zeroize();
        tag
    }
}

fn ccm_counter_block(nonce: &[u8], counter: u64, ell: usize) -> [u8; 16] {
    let mut block = [0u8; 16];
    block[0] = (ell - 1) as u8;
    block[1..1 + nonce.len()].copy_from_slice(nonce);
    let bytes = counter.to_be_bytes();
    block[16 - ell..16].copy_from_slice(&bytes[8 - ell..]);
    block
}

/// One-shot AES-CCM (SP 800-38C). Returns the transformed bytes and the full
/// 16-byte MAC; callers truncate/compare to the configured tag length.
fn ccm_crypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    tag_len: usize,
    data: &[u8],
    encrypt: bool,
) -> Result<(Vec<u8>, [u8; 16]), CipherError> {
    if !(7..=13).contains(&nonce.len()) {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    if !(4..=16).contains(&tag_len) || !tag_len.is_multiple_of(2) {
        return Err(CipherError::new(CipherErrorCode::Tag));
    }
    let cipher = AesBlockCipher::new(key)?;
    let ell = 15 - nonce.len();
    // RFC 3610 / SP 800-38C: the plaintext length must fit in `ell` octets
    // of B_0 before it is formatted (and the CTR counter, which shares the
    // same field width, must never reach 2^(8*ell)).
    if ell < 8 && (data.len() as u64) >= (1u64 << (8 * ell)) {
        return Err(CipherError::new(CipherErrorCode::Limit));
    }
    let mut b0 = [0u8; 16];
    b0[0] = ((u8::from(!aad.is_empty())) << 6)
        | (((tag_len - 2) / 2) as u8).wrapping_shl(3)
        | ((ell - 1) as u8);
    b0[1..1 + nonce.len()].copy_from_slice(nonce);
    let len_bytes = (data.len() as u64).to_be_bytes();
    b0[1 + nonce.len()..16].copy_from_slice(&len_bytes[8 - ell..]);
    // CTR-transform first: the CBC-MAC always runs over the plaintext, so
    // decryption MACs the recovered bytes (and only returns them after the
    // caller verifies the tag).
    let mut out = Vec::with_capacity(data.len());
    let mut counter: u64 = 1;
    let mut offset = 0usize;
    while offset < data.len() {
        if ell < 8 && counter >= (1u64 << (8 * ell)) {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        let mut ks = ccm_counter_block(nonce, counter, ell);
        cipher.encrypt_block(&mut ks);
        let take = 16.min(data.len() - offset);
        for i in 0..take {
            out.push(data[offset + i] ^ ks[i]);
        }
        ks.zeroize();
        counter += 1;
        offset += take;
    }
    let mac_input: &[u8] = if encrypt { data } else { &out };
    let mac = ccm_mac(&cipher, &b0, aad, mac_input);
    let mut counter0 = ccm_counter_block(nonce, 0, ell);
    cipher.encrypt_block(&mut counter0);
    let mut tag = [0u8; 16];
    for i in 0..16 {
        tag[i] = mac[i] ^ counter0[i];
    }
    counter0.zeroize();
    Ok((out, tag))
}

fn ccm_mac(cipher: &AesBlockCipher, b0: &[u8; 16], aad: &[u8], data: &[u8]) -> [u8; 16] {
    let mut state = *b0;
    cipher.encrypt_block(&mut state);
    // SP 800-38C formatting: the associated-data segment (length encoding
    // plus AAD) and the payload segment are each zero-padded to a multiple
    // of 16 bytes before CBC-MAC chaining. Blocks stream through the
    // fixed `[u8; 16]` staging buffer; no full-segment copy is retained.
    let mut pending = [0u8; 16];
    let mut pending_len = 0usize;
    if !aad.is_empty() {
        if aad.len() < 65280 {
            let mut enc = [0u8; 2];
            enc.copy_from_slice(&(aad.len() as u16).to_be_bytes());
            ccm_mac_process(cipher, &mut state, &mut pending, &mut pending_len, &enc);
        } else if (aad.len() as u64) < (1u64 << 32) {
            let mut enc = [0u8; 6];
            enc[..2].copy_from_slice(&0xfffeu16.to_be_bytes());
            enc[2..6].copy_from_slice(&(aad.len() as u32).to_be_bytes());
            ccm_mac_process(cipher, &mut state, &mut pending, &mut pending_len, &enc);
        } else {
            let mut enc = [0u8; 10];
            enc[..2].copy_from_slice(&0xffffu16.to_be_bytes());
            enc[2..10].copy_from_slice(&(aad.len() as u64).to_be_bytes());
            ccm_mac_process(cipher, &mut state, &mut pending, &mut pending_len, &enc);
        }
        ccm_mac_process(cipher, &mut state, &mut pending, &mut pending_len, aad);
        ccm_mac_finish_segment(cipher, &mut state, &mut pending, &mut pending_len);
    }
    ccm_mac_process(cipher, &mut state, &mut pending, &mut pending_len, data);
    ccm_mac_finish_segment(cipher, &mut state, &mut pending, &mut pending_len);
    pending.zeroize();
    state
}

/// Output of [`cipher_encrypt`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CipherEncryptResult {
    /// Encrypted ciphertext bytes.
    pub ciphertext: Vec<u8>,
    /// 16-byte authentication tag when using GCM; `None` for CBC.
    pub tag: Option<[u8; TAG_LEN]>,
}

/// One-shot bounded symmetric encryption.
///
/// Validates `key` and `iv` lengths for the algorithm, enforces
/// [`MAX_CIPHER_INPUT_BYTES`] and [`MAX_CIPHER_AAD_BYTES`], rejects `aad` on
/// non-AEAD ciphers, and zeroizes internal key and plaintext buffers.
pub fn cipher_encrypt(
    algorithm: SymmetricAlgorithm,
    key: &[u8],
    iv: &[u8],
    aad: Option<&[u8]>,
    padding: bool,
    plaintext: &[u8],
) -> Result<CipherEncryptResult, CipherError> {
    if key.len() != algorithm.key_len() {
        return Err(CipherError::new(CipherErrorCode::Key));
    }
    if !algorithm.iv_valid(iv.len()) {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    if plaintext.len() > MAX_CIPHER_INPUT_BYTES {
        return Err(CipherError::new(CipherErrorCode::Limit));
    }
    if !algorithm.is_aead() && aad.is_some() {
        return Err(CipherError::new(CipherErrorCode::Unsupported));
    }
    let aad_bytes = aad.unwrap_or(&[]);
    if aad_bytes.len() > MAX_CIPHER_AAD_BYTES {
        return Err(CipherError::new(CipherErrorCode::Limit));
    }
    let mut state = CipherState::new_symmetric(
        CipherDirection::Encrypt,
        algorithm,
        key,
        iv,
        padding,
        CipherLimits::default(),
        Arc::new(CipherBudget::default()),
    )?;
    if aad.is_some() {
        state.set_aad(aad_bytes.to_vec())?;
    }
    let mut ciphertext = state.update(plaintext)?;
    ciphertext.extend(state.finalize()?);
    let tag = if algorithm.is_aead() {
        let full = state.auth_tag()?;
        let mut tag_bytes = [0u8; TAG_LEN];
        tag_bytes.copy_from_slice(&full[..TAG_LEN]);
        Some(tag_bytes)
    } else {
        None
    };
    Ok(CipherEncryptResult { ciphertext, tag })
}

/// One-shot bounded symmetric decryption.
///
/// Validates `key`, `iv`, and AEAD `tag` lengths (tags may be truncated to
/// 4..=16 bytes), enforces [`MAX_CIPHER_INPUT_BYTES`] and
/// [`MAX_CIPHER_AAD_BYTES`], rejects `aad` or `tag` on non-AEAD ciphers, and
/// zeroizes internal key and plaintext buffers.
pub fn cipher_decrypt(
    algorithm: SymmetricAlgorithm,
    key: &[u8],
    iv: &[u8],
    aad: Option<&[u8]>,
    tag: Option<&[u8]>,
    padding: bool,
    ciphertext: &[u8],
) -> Result<Vec<u8>, CipherError> {
    if key.len() != algorithm.key_len() {
        return Err(CipherError::new(CipherErrorCode::Key));
    }
    if !algorithm.iv_valid(iv.len()) {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    if ciphertext.len() > MAX_CIPHER_INPUT_BYTES {
        return Err(CipherError::new(CipherErrorCode::Limit));
    }
    let tag_len = match tag {
        Some(bytes) => bytes.len(),
        None => TAG_LEN,
    };
    let mut state = CipherState::new_symmetric_with_tag_len(
        CipherDirection::Decrypt,
        algorithm,
        key,
        iv,
        padding,
        CipherLimits::default(),
        Arc::new(CipherBudget::default()),
        tag_len,
    )?;
    if algorithm.is_aead() {
        let aad_bytes = aad.unwrap_or(&[]);
        if aad_bytes.len() > MAX_CIPHER_AAD_BYTES {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        if aad.is_some() {
            state.set_aad(aad_bytes.to_vec())?;
        }
        let tag_bytes = tag.ok_or_else(|| CipherError::new(CipherErrorCode::MissingTag))?;
        state.set_tag(tag_bytes)?;
    } else if aad.is_some() || tag.is_some() {
        return Err(CipherError::new(CipherErrorCode::Unsupported));
    }
    // Hold recovered plaintext zeroized until finalize has verified the
    // tag (or padding); a failed verification wipes it on drop.
    let mut plaintext = Zeroizing::new(state.update(ciphertext)?);
    plaintext.extend(state.finalize()?);
    Ok(std::mem::take(&mut *plaintext))
}

/// Supported stateful cipher algorithms.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CipherAlgorithm {
    /// AES-256 in CBC mode (unauthenticated).
    Aes256Cbc,
    /// AES-256 in GCM mode (AEAD).
    Aes256Gcm,
}

impl CipherAlgorithm {
    /// Parse an algorithm name case-insensitively (`aes-256-cbc` or
    /// `aes-256-gcm`).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("aes-256-cbc") {
            Some(Self::Aes256Cbc)
        } else if name.eq_ignore_ascii_case("aes-256-gcm") {
            Some(Self::Aes256Gcm)
        } else {
            None
        }
    }

    /// Required IV or nonce length in bytes.
    #[must_use]
    pub const fn iv_len(self) -> usize {
        match self {
            Self::Aes256Cbc => CBC_IV_LEN,
            Self::Aes256Gcm => GCM_IV_LEN,
        }
    }
}

impl From<CipherAlgorithm> for SymmetricAlgorithm {
    fn from(algorithm: CipherAlgorithm) -> Self {
        match algorithm {
            CipherAlgorithm::Aes256Cbc => Self::Aes256Cbc,
            CipherAlgorithm::Aes256Gcm => Self::Aes256Gcm,
        }
    }
}

/// Cipher operation direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CipherDirection {
    /// Encrypt plaintext to ciphertext.
    Encrypt,
    /// Decrypt ciphertext to plaintext.
    Decrypt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Buffering,
    Finalized,
}

/// Per-object size bounds, overridable in tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CipherLimits {
    /// Largest buffered input accepted by one cipher object.
    pub max_input: usize,
    /// Largest GCM associated-data buffer accepted by one cipher object.
    pub max_aad: usize,
}

impl Default for CipherLimits {
    fn default() -> Self {
        Self {
            max_input: MAX_CIPHER_INPUT_BYTES,
            max_aad: MAX_CIPHER_AAD_BYTES,
        }
    }
}

/// Stable machine-readable failure category for [`CipherError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum CipherErrorCode {
    /// The algorithm name is not one of the two supported names.
    Algorithm,
    /// The key is not exactly 32 bytes.
    Key,
    /// The IV or nonce is not the algorithm's required length.
    Iv,
    /// The tag is not exactly 16 bytes.
    Tag,
    /// Decryption was finalized without setting a tag.
    MissingTag,
    /// The GCM tag did not verify.
    Authentication,
    /// CBC padding or a no-padding block length is invalid.
    Padding,
    /// The operation is not valid in the object's current state.
    State,
    /// The cipher handle was closed.
    Closed,
    /// The operation is not supported for this algorithm or direction.
    Unsupported,
    /// An input or allocation exceeded a documented bound.
    Limit,
    /// Too many cipher objects are open.
    TooManyObjects,
    /// The aggregate cipher buffer budget is full.
    Busy,
    /// An internal invariant failed.
    Internal,
}

impl CipherErrorCode {
    /// Stable `VAEL_CRYPTO_*` code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Algorithm => "VAEL_CRYPTO_ALGORITHM",
            Self::Key => "VAEL_CRYPTO_KEY",
            Self::Iv => "VAEL_CRYPTO_IV",
            Self::Tag | Self::MissingTag => "VAEL_CRYPTO_TAG",
            Self::Authentication => "VAEL_CRYPTO_AUTH",
            Self::Padding => "VAEL_CRYPTO_PADDING",
            Self::State => "VAEL_CRYPTO_STATE",
            Self::Closed => "VAEL_CRYPTO_CLOSED",
            Self::Unsupported => "VAEL_CRYPTO_UNSUPPORTED",
            Self::Limit => "VAEL_CRYPTO_LIMIT",
            Self::TooManyObjects => "VAEL_CRYPTO_TOO_MANY_OBJECTS",
            Self::Busy => "VAEL_CRYPTO_BUSY",
            Self::Internal => "VAEL_CRYPTO_INTERNAL",
        }
    }

    /// Fixed human-readable message for this failure category.
    #[must_use]
    pub const fn default_message(self) -> &'static str {
        match self {
            Self::Algorithm => "unsupported cipher algorithm",
            Self::Key => "key must be exactly 32 bytes",
            Self::Iv => "iv has the wrong length for the cipher algorithm",
            Self::Tag => "authentication tag must be exactly 16 bytes",
            Self::MissingTag => "authentication tag is required before final",
            Self::Authentication => "authentication failed",
            Self::Padding => "invalid cipher padding or block length",
            Self::State => "cipher operation is not valid in the current state",
            Self::Closed => "the cipher object is closed",
            Self::Unsupported => "operation is not supported for this cipher",
            Self::Limit => "input exceeds the cipher size limit",
            Self::TooManyObjects => "too many cipher objects are open",
            Self::Busy => "too much cipher buffering is pending",
            Self::Internal => "the cipher operation failed internally",
        }
    }
}

impl fmt::Display for CipherErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Failure returned by stateful cipher operations.
///
/// Messages are fixed per [`CipherErrorCode`] and never echo keys, IVs,
/// plaintexts, ciphertexts, or tags.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("{}", .code.default_message())]
#[non_exhaustive]
pub struct CipherError {
    code: CipherErrorCode,
}

impl CipherError {
    /// Create an error for `code`.
    #[must_use]
    pub const fn new(code: CipherErrorCode) -> Self {
        Self { code }
    }

    /// The stable failure category.
    #[must_use]
    pub const fn code(self) -> CipherErrorCode {
        self.code
    }

    /// Fixed message safe to expose to callers.
    #[must_use]
    pub const fn message(self) -> &'static str {
        self.code.default_message()
    }
}

#[derive(Default)]
struct CipherBudgetState {
    open: usize,
    bytes: usize,
}

/// Shared open-object and aggregate-buffer budget for stateful ciphers.
pub struct CipherBudget {
    max_open: usize,
    max_bytes: usize,
    state: Mutex<CipherBudgetState>,
}

impl Default for CipherBudget {
    fn default() -> Self {
        Self::with_limits(MAX_OPEN_CIPHERS, MAX_OPEN_CIPHER_BYTES)
    }
}

impl CipherBudget {
    /// Create a budget with explicit open-object and aggregate-byte caps.
    #[must_use]
    pub fn with_limits(max_open: usize, max_bytes: usize) -> Self {
        Self {
            max_open,
            max_bytes,
            state: Mutex::new(CipherBudgetState::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, CipherBudgetState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Reserve one open cipher slot, releasing it when the returned guard drops.
    pub fn reserve_open(self: &Arc<Self>) -> Result<OpenReservation, CipherError> {
        let mut state = self.lock();
        if state.open >= self.max_open {
            return Err(CipherError::new(CipherErrorCode::TooManyObjects));
        }
        state.open += 1;
        Ok(OpenReservation {
            budget: Arc::clone(self),
        })
    }

    /// Charge `bytes` retained output against this budget.
    pub fn charge(self: &Arc<Self>, bytes: usize) -> Result<(), CipherError> {
        if bytes == 0 {
            return Ok(());
        }
        let mut state = self.lock();
        let next = state
            .bytes
            .checked_add(bytes)
            .ok_or_else(|| CipherError::new(CipherErrorCode::Busy))?;
        if next > self.max_bytes {
            return Err(CipherError::new(CipherErrorCode::Busy));
        }
        state.bytes = next;
        Ok(())
    }

    /// Release a previous [`Self::charge`] of `bytes`.
    pub fn release(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut state = self.lock();
        state.bytes = state.bytes.saturating_sub(bytes);
    }
}

/// RAII open-object reservation released on drop.
pub struct OpenReservation {
    budget: Arc<CipherBudget>,
}

impl Drop for OpenReservation {
    fn drop(&mut self) {
        let mut state = self.budget.lock();
        state.open = state.open.saturating_sub(1);
    }
}

struct Buffered {
    budget: Arc<CipherBudget>,
    max: usize,
    bytes: Zeroizing<Vec<u8>>,
    charged: usize,
}

impl Buffered {
    fn new(budget: Arc<CipherBudget>, max: usize) -> Self {
        Self {
            budget,
            max,
            bytes: Zeroizing::new(Vec::new()),
            charged: 0,
        }
    }

    fn from_vec(
        budget: Arc<CipherBudget>,
        max: usize,
        bytes: Vec<u8>,
    ) -> Result<Self, CipherError> {
        let bytes = Zeroizing::new(bytes);
        if bytes.len() > max {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        budget.charge(bytes.len())?;
        let charged = bytes.len();
        Ok(Self {
            budget,
            max,
            bytes,
            charged,
        })
    }

    fn append(&mut self, data: &[u8]) -> Result<(), CipherError> {
        let next = self
            .bytes
            .len()
            .checked_add(data.len())
            .ok_or_else(|| CipherError::new(CipherErrorCode::Limit))?;
        if next > self.max {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        if data.is_empty() {
            return Ok(());
        }
        self.budget.charge(data.len())?;
        if self.bytes.try_reserve(data.len()).is_err() {
            self.budget.release(data.len());
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        self.bytes.extend_from_slice(data);
        self.charged += data.len();
        Ok(())
    }

    fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Wipe retained bytes and release their budget charge.
    fn clear(&mut self) {
        for byte in self.bytes.iter_mut() {
            byte.zeroize();
        }
        self.bytes.clear();
        if self.charged > 0 {
            self.budget.release(self.charged);
            self.charged = 0;
        }
    }

    fn drain_front(&mut self, count: usize) -> Vec<u8> {
        let drained: Vec<u8> = self.bytes.drain(..count).collect();
        self.charged = self.charged.saturating_sub(count);
        self.budget.release(count);
        drained
    }

    fn into_vec(mut self) -> Vec<u8> {
        std::mem::take(&mut *self.bytes)
    }
}

impl Drop for Buffered {
    fn drop(&mut self) {
        if self.charged > 0 {
            self.budget.release(self.charged);
            self.charged = 0;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockMode {
    Cbc,
    Ecb,
    Ctr,
    Cfb,
    Ofb,
}

struct BlockCore {
    cipher: AesBlockCipher,
    mode: BlockMode,
    chain: [u8; 16],
    ks: [u8; 16],
    ks_pos: usize,
    next_chain: [u8; 16],
}

impl Drop for BlockCore {
    fn drop(&mut self) {
        self.chain.zeroize();
        self.ks.zeroize();
        self.next_chain.zeroize();
    }
}

impl BlockCore {
    fn new(mode: BlockMode, key: &[u8], iv: &[u8]) -> Result<Self, CipherError> {
        let cipher = AesBlockCipher::new(key)?;
        let mut chain = [0u8; 16];
        let take = iv.len().min(16);
        chain[..take].copy_from_slice(&iv[..take]);
        Ok(Self {
            cipher,
            mode,
            chain,
            ks: [0u8; 16],
            ks_pos: 16,
            next_chain: [0u8; 16],
        })
    }

    /// Processes one full block for CBC/ECB (chain updated in place).
    fn process_block(&mut self, block: &mut [u8; 16], encrypt: bool) {
        match (self.mode, encrypt) {
            (BlockMode::Cbc, true) => {
                for i in 0..16 {
                    block[i] ^= self.chain[i];
                }
                self.cipher.encrypt_block(block);
                self.chain = *block;
            }
            (BlockMode::Cbc, false) => {
                let previous = self.chain;
                let ciphertext = *block;
                self.cipher.decrypt_block(block);
                for i in 0..16 {
                    block[i] ^= previous[i];
                }
                self.chain = ciphertext;
            }
            (BlockMode::Ecb, true) => self.cipher.encrypt_block(block),
            (BlockMode::Ecb, false) => self.cipher.decrypt_block(block),
            _ => unreachable!(),
        }
    }

    /// XORs `data` with the CTR/CFB/OFB keystream, emitting every byte.
    fn process_stream(&mut self, data: &[u8], encrypt: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        for &byte in data {
            if self.ks_pos == 16 {
                match self.mode {
                    BlockMode::Ctr => {
                        self.ks = self.chain;
                        self.cipher.encrypt_block(&mut self.ks);
                        self.chain = inc128_be(self.chain);
                    }
                    BlockMode::Cfb => {
                        self.ks = self.chain;
                        self.cipher.encrypt_block(&mut self.ks);
                        self.next_chain = [0u8; 16];
                    }
                    BlockMode::Ofb => {
                        self.cipher.encrypt_block(&mut self.chain);
                        self.ks = self.chain;
                    }
                    _ => unreachable!(),
                }
                self.ks_pos = 0;
            }
            let produced = byte ^ self.ks[self.ks_pos];
            out.push(produced);
            if self.mode == BlockMode::Cfb {
                // Encryption feeds the produced ciphertext block forward;
                // decryption feeds the consumed ciphertext block.
                self.next_chain[self.ks_pos] = if encrypt { produced } else { byte };
            }
            self.ks_pos += 1;
            if self.mode == BlockMode::Cfb && self.ks_pos == 16 {
                self.chain = self.next_chain;
            }
        }
        out
    }
}

fn inc128_be(mut block: [u8; 16]) -> [u8; 16] {
    let value = u128::from_be_bytes(block).wrapping_add(1);
    block.copy_from_slice(&value.to_be_bytes());
    block
}

enum StreamCore {
    Gcm(Box<GcmCore>),
    ChaCha(Box<ChaChaCore>),
    Block(Box<BlockCore>),
    Ccm(Box<CcmCore>),
}

/// Core stateful cipher machine shared by [`Encryptor`], [`Decryptor`],
/// [`CipherTable`], and runtime resource wrappers.
///
/// `update` returns the bytes emitted so far (block-aligned for CBC/ECB,
/// immediate for stream modes and AEAD); `finalize` returns only the tail.
pub struct CipherState {
    algorithm: SymmetricAlgorithm,
    direction: CipherDirection,
    key: Zeroizing<Vec<u8>>,
    iv: Zeroizing<Vec<u8>>,
    padding: bool,
    stage: Stage,
    saw_update: bool,
    pending: Buffered,
    total_input: usize,
    aad: Option<Buffered>,
    tag: Option<Zeroizing<Vec<u8>>>,
    tag_len: usize,
    ccm_plain_len: Option<u64>,
    ccm_update_count: usize,
    ccm_failed: bool,
    core: Option<StreamCore>,
    limits: CipherLimits,
    budget: Arc<CipherBudget>,
}

impl CipherState {
    /// Construct a new cipher state with explicit `limits` and `budget`.
    pub fn new(
        direction: CipherDirection,
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        limits: CipherLimits,
        budget: Arc<CipherBudget>,
    ) -> Result<Self, CipherError> {
        Self::new_symmetric(
            direction,
            algorithm.into(),
            key,
            iv,
            padding,
            limits,
            budget,
        )
    }

    /// Construct a new stateful cipher with the default 16-byte AEAD tag.
    pub fn new_symmetric(
        direction: CipherDirection,
        algorithm: SymmetricAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        limits: CipherLimits,
        budget: Arc<CipherBudget>,
    ) -> Result<Self, CipherError> {
        Self::new_symmetric_with_tag_len(
            direction, algorithm, key, iv, padding, limits, budget, TAG_LEN,
        )
    }

    /// Construct a new stateful cipher with an explicit AEAD tag length
    /// (`4..=16`; CCM additionally requires an even length).
    #[allow(clippy::too_many_arguments)]
    pub fn new_symmetric_with_tag_len(
        direction: CipherDirection,
        algorithm: SymmetricAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        limits: CipherLimits,
        budget: Arc<CipherBudget>,
        tag_len: usize,
    ) -> Result<Self, CipherError> {
        if key.len() != algorithm.key_len() {
            return Err(CipherError::new(CipherErrorCode::Key));
        }
        if !algorithm.iv_valid(iv.len()) {
            return Err(CipherError::new(CipherErrorCode::Iv));
        }
        if algorithm.is_aead() && !auth_tag_len_valid(algorithm, tag_len) {
            return Err(CipherError::new(CipherErrorCode::Tag));
        }
        let key_bytes = Zeroizing::new(key.to_vec());
        let iv_bytes = Zeroizing::new(iv.to_vec());
        Ok(Self {
            algorithm,
            direction,
            key: key_bytes,
            iv: iv_bytes,
            padding,
            stage: Stage::Buffering,
            saw_update: false,
            pending: Buffered::new(Arc::clone(&budget), limits.max_input),
            total_input: 0,
            aad: None,
            tag: None,
            tag_len,
            ccm_plain_len: None,
            ccm_update_count: 0,
            ccm_failed: false,
            core: None,
            limits,
            budget,
        })
    }

    /// Configured legacy 256-bit algorithm.
    #[must_use]
    pub const fn algorithm(&self) -> CipherAlgorithm {
        if self.algorithm.is_aead() {
            CipherAlgorithm::Aes256Gcm
        } else {
            CipherAlgorithm::Aes256Cbc
        }
    }

    /// Configured symmetric algorithm (AES-128/192/256 GCM or CBC).
    #[must_use]
    pub const fn symmetric_algorithm(&self) -> SymmetricAlgorithm {
        self.algorithm
    }

    /// Configured per-object size limits.
    #[must_use]
    pub const fn limits(&self) -> CipherLimits {
        self.limits
    }

    /// Shared budget this state charges buffered bytes against.
    #[must_use]
    pub fn budget(&self) -> Arc<CipherBudget> {
        Arc::clone(&self.budget)
    }

    /// Bytes this object may still accept through [`Self::update`].
    #[must_use]
    pub fn remaining_input(&self) -> usize {
        self.limits.max_input.saturating_sub(self.total_input)
    }

    fn block_mode(algorithm: SymmetricAlgorithm) -> Option<BlockMode> {
        match algorithm {
            SymmetricAlgorithm::Aes128Cbc
            | SymmetricAlgorithm::Aes192Cbc
            | SymmetricAlgorithm::Aes256Cbc => Some(BlockMode::Cbc),
            SymmetricAlgorithm::Aes128Ecb
            | SymmetricAlgorithm::Aes192Ecb
            | SymmetricAlgorithm::Aes256Ecb => Some(BlockMode::Ecb),
            SymmetricAlgorithm::Aes128Ctr
            | SymmetricAlgorithm::Aes192Ctr
            | SymmetricAlgorithm::Aes256Ctr => Some(BlockMode::Ctr),
            SymmetricAlgorithm::Aes128Cfb
            | SymmetricAlgorithm::Aes192Cfb
            | SymmetricAlgorithm::Aes256Cfb => Some(BlockMode::Cfb),
            SymmetricAlgorithm::Aes128Ofb
            | SymmetricAlgorithm::Aes192Ofb
            | SymmetricAlgorithm::Aes256Ofb => Some(BlockMode::Ofb),
            _ => None,
        }
    }

    fn ensure_core(&mut self) -> Result<(), CipherError> {
        if self.core.is_some() {
            return Ok(());
        }
        let aad = self.aad.take().map(Buffered::into_vec).unwrap_or_default();
        let core = if self.algorithm.is_gcm() {
            StreamCore::Gcm(Box::new(GcmCore::new(&self.key, &self.iv, &aad)?))
        } else if matches!(self.algorithm, SymmetricAlgorithm::ChaCha20Poly1305) {
            StreamCore::ChaCha(Box::new(ChaChaCore::new(&self.key, &self.iv, &aad)?))
        } else if self.algorithm.is_ccm() {
            // CCM cores are built by update_ccm_encrypt (encrypt) or not at
            // all (decrypt uses the buffered one-shot path at finalize).
            if !aad.is_empty() {
                let restored =
                    Buffered::from_vec(Arc::clone(&self.budget), self.limits.max_aad, aad)?;
                self.aad = Some(restored);
            }
            return Ok(());
        } else {
            let mode = Self::block_mode(self.algorithm)
                .ok_or_else(|| CipherError::new(CipherErrorCode::Unsupported))?;
            StreamCore::Block(Box::new(BlockCore::new(mode, &self.key, &self.iv)?))
        };
        self.core = Some(core);
        Ok(())
    }

    /// Feeds input bytes and returns the output emitted by this call:
    /// block-aligned output for CBC/ECB, immediate output for CTR/CFB/OFB
    /// and AEAD stream modes, and empty output for CCM (which is buffered
    /// because its MAC header encodes the total length).
    pub fn update(&mut self, data: &[u8]) -> Result<Vec<u8>, CipherError> {
        if self.stage != Stage::Buffering {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        let next_total = self
            .total_input
            .checked_add(data.len())
            .ok_or_else(|| CipherError::new(CipherErrorCode::Limit))?;
        if next_total > self.limits.max_input {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        let encrypt = self.direction == CipherDirection::Encrypt;
        if self.algorithm.is_ccm() {
            if encrypt {
                let out = self.update_ccm_encrypt(data)?;
                self.saw_update = true;
                self.total_input = next_total;
                return Ok(out);
            }
            // CCM decryption buffers the single update call and emits
            // nothing until finalize verifies the tag (matching Node).
            if self.ccm_failed || self.ccm_update_count > 0 {
                self.ccm_failed = true;
                return Err(CipherError::new(CipherErrorCode::State));
            }
            self.ccm_update_count += 1;
            if let Err(error) = ccm_check_total_len(self.iv.len(), data.len() as u64) {
                self.ccm_failed = true;
                return Err(error);
            }
            self.pending.append(data)?;
            self.saw_update = true;
            self.total_input = next_total;
            return Ok(Vec::new());
        }
        self.ensure_core()?;
        let mut out: Vec<u8> = Vec::new();
        if matches!(self.core, Some(StreamCore::Gcm(_))) {
            let core = match self.core.as_mut() {
                Some(StreamCore::Gcm(core)) => core,
                _ => unreachable!(),
            };
            for slice in data.chunks(8192) {
                out.extend(core.process(slice, encrypt)?);
            }
            self.saw_update = true;
            self.total_input = next_total;
            return Ok(out);
        }
        if matches!(self.core, Some(StreamCore::ChaCha(_))) {
            let core = match self.core.as_mut() {
                Some(StreamCore::ChaCha(core)) => core,
                _ => unreachable!(),
            };
            for slice in data.chunks(8192) {
                out.extend(core.process(slice, encrypt)?);
            }
            self.saw_update = true;
            self.total_input = next_total;
            return Ok(out);
        }
        // Block modes buffer at most one slice plus a partial block.
        for slice in data.chunks(8192) {
            self.pending.append(slice)?;
            let mode = match self.core.as_ref() {
                Some(StreamCore::Block(core)) => core.mode,
                _ => unreachable!(),
            };
            match mode {
                BlockMode::Cbc | BlockMode::Ecb => {
                    let mut emit_len = self.pending.len() & !15;
                    if !encrypt && self.padding && emit_len > 0 {
                        // Hold back the final block for padding removal.
                        emit_len -= 16;
                    }
                    if emit_len > 0 {
                        let blocks = self.pending.drain_front(emit_len);
                        let core = match self.core.as_mut() {
                            Some(StreamCore::Block(core)) => core,
                            _ => unreachable!(),
                        };
                        for chunk in blocks.as_chunks::<16>().0 {
                            let mut block = *chunk;
                            core.process_block(&mut block, encrypt);
                            out.extend_from_slice(&block);
                        }
                    }
                }
                BlockMode::Ctr | BlockMode::Cfb | BlockMode::Ofb => {
                    let buffered = self.pending.drain_front(self.pending.len());
                    let core = match self.core.as_mut() {
                        Some(StreamCore::Block(core)) => core,
                        _ => unreachable!(),
                    };
                    out.extend(core.process_stream(&buffered, encrypt));
                }
            }
        }
        // Only account the input once it has been consumed successfully.
        self.saw_update = true;
        self.total_input = next_total;
        Ok(out)
    }

    /// Single-update CCM encryption: builds the streaming core on the first
    /// (and only) update with the declared plaintext length, or the length
    /// of this call when none was declared, and emits ciphertext.
    fn update_ccm_encrypt(&mut self, data: &[u8]) -> Result<Vec<u8>, CipherError> {
        if self.ccm_failed || self.ccm_update_count > 0 {
            self.ccm_failed = true;
            return Err(CipherError::new(CipherErrorCode::State));
        }
        self.ccm_update_count += 1;
        if let Some(declared) = self.ccm_plain_len
            && data.len() as u64 != declared
        {
            self.ccm_failed = true;
            return Err(CipherError::new(CipherErrorCode::State));
        }
        let total = self.ccm_plain_len.unwrap_or(data.len() as u64);
        if let Err(error) = ccm_check_total_len(self.iv.len(), total) {
            self.ccm_failed = true;
            return Err(error);
        }
        if self.core.is_none() {
            let aad = self.aad.take().map(Buffered::into_vec).unwrap_or_default();
            let core = CcmCore::new(&self.key, &self.iv, &aad, self.tag_len, total)?;
            self.core = Some(StreamCore::Ccm(Box::new(core)));
        }
        match self.core.as_mut() {
            Some(StreamCore::Ccm(core)) => core.process_encrypt(data),
            _ => Err(CipherError::new(CipherErrorCode::State)),
        }
    }

    /// Declares the total CCM plaintext/ciphertext length up front
    /// (Node's `setAAD(aad, { plaintextLength })` / create-option state).
    /// Validated against the RFC 3610 `2^(8*ell) - 1` limit for this nonce.
    pub fn set_ccm_plaintext_length(&mut self, plaintext_length: u64) -> Result<(), CipherError> {
        if !self.algorithm.is_ccm() {
            return Err(CipherError::new(CipherErrorCode::Unsupported));
        }
        if self.stage != Stage::Buffering || self.ccm_update_count > 0 {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        ccm_check_total_len(self.iv.len(), plaintext_length)?;
        self.ccm_plain_len = Some(plaintext_length);
        Ok(())
    }

    /// Declared CCM plaintext length, when one has been set.
    #[must_use]
    pub const fn ccm_plaintext_length(&self) -> Option<u64> {
        self.ccm_plain_len
    }

    /// Set associated data once, before any [`Self::update`] or
    /// [`Self::finalize`]. AEAD algorithms only.
    pub fn set_aad(&mut self, aad: Vec<u8>) -> Result<(), CipherError> {
        if !self.algorithm.is_aead() {
            return Err(CipherError::new(CipherErrorCode::Unsupported));
        }
        if self.stage != Stage::Buffering || self.saw_update || self.aad.is_some() {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        if aad.len() > self.limits.max_aad {
            return Err(CipherError::new(CipherErrorCode::Limit));
        }
        self.aad = Some(Buffered::from_vec(
            Arc::clone(&self.budget),
            self.limits.max_aad,
            aad,
        )?);
        Ok(())
    }

    /// Set the authentication tag (`tag_len` bytes) for AEAD decryption
    /// before [`Self::finalize`].
    pub fn set_tag(&mut self, tag: &[u8]) -> Result<(), CipherError> {
        if !self.algorithm.is_aead() || self.direction != CipherDirection::Decrypt {
            return Err(CipherError::new(CipherErrorCode::Unsupported));
        }
        if self.stage != Stage::Buffering {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        if tag.len() != self.tag_len {
            return Err(CipherError::new(CipherErrorCode::Tag));
        }
        if self.tag.is_some() {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        self.tag = Some(Zeroizing::new(tag.to_vec()));
        Ok(())
    }

    /// Enable or disable PKCS#7 padding for CBC/ECB before [`Self::finalize`].
    pub fn set_padding(&mut self, padding: bool) -> Result<(), CipherError> {
        if !self.algorithm.allows_padding() {
            return Err(CipherError::new(CipherErrorCode::Unsupported));
        }
        if self.stage != Stage::Buffering {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        self.padding = padding;
        Ok(())
    }

    /// Retrieve the AEAD authentication tag (`tag_len` bytes) after
    /// [`Self::finalize`].
    pub fn auth_tag(&self) -> Result<Vec<u8>, CipherError> {
        if !self.algorithm.is_aead() || self.direction != CipherDirection::Encrypt {
            return Err(CipherError::new(CipherErrorCode::Unsupported));
        }
        if self.stage != Stage::Finalized {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        self.tag
            .as_ref()
            .map(|tag| tag.to_vec())
            .ok_or_else(|| CipherError::new(CipherErrorCode::State))
    }

    /// Finalize and return the remaining output bytes (after any bytes
    /// already emitted by [`Self::update`]).
    pub fn finalize(&mut self) -> Result<Vec<u8>, CipherError> {
        if self.stage != Stage::Buffering {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        self.stage = Stage::Finalized;
        let encrypt = self.direction == CipherDirection::Encrypt;
        if self.algorithm.is_ccm() {
            if self.ccm_failed {
                return Err(CipherError::new(CipherErrorCode::State));
            }
            if encrypt {
                return self.finalize_ccm_encrypt();
            }
            let aad = self.aad.take().map(Buffered::into_vec).unwrap_or_default();
            let input = std::mem::replace(
                &mut self.pending,
                Buffered::new(Arc::clone(&self.budget), self.limits.max_input),
            )
            .into_vec();
            if let Some(declared) = self.ccm_plain_len
                && input.len() as u64 != declared
            {
                return Err(CipherError::new(CipherErrorCode::State));
            }
            return self.finalize_ccm(input, &aad, encrypt);
        }
        self.ensure_core()?;
        match self.core.take() {
            Some(StreamCore::Gcm(mut core)) => {
                let computed = core.finish_tag();
                self.finish_aead(&computed, encrypt)?;
                Ok(Vec::new())
            }
            Some(StreamCore::ChaCha(core)) => {
                let computed = core.finish_tag();
                self.finish_aead(&computed, encrypt)?;
                Ok(Vec::new())
            }
            Some(StreamCore::Block(mut core)) => self.finalize_block(&mut core, encrypt),
            Some(StreamCore::Ccm(_)) => unreachable!(),
            None => Err(CipherError::new(CipherErrorCode::State)),
        }
    }

    fn finish_aead(&mut self, computed: &[u8; 16], encrypt: bool) -> Result<(), CipherError> {
        if encrypt {
            self.tag = Some(Zeroizing::new(computed[..self.tag_len].to_vec()));
            return Ok(());
        }
        let provided = self
            .tag
            .take()
            .ok_or_else(|| CipherError::new(CipherErrorCode::MissingTag))?;
        let expected = &computed[..self.tag_len];
        if !ct_eq(expected, provided.as_slice()) {
            return Err(CipherError::new(CipherErrorCode::Authentication));
        }
        Ok(())
    }

    fn finalize_ccm_encrypt(&mut self) -> Result<Vec<u8>, CipherError> {
        let core = match self.core.take() {
            Some(StreamCore::Ccm(core)) => core,
            _ => {
                // No update call: an empty message (declared length must be
                // zero when one was declared).
                if matches!(self.ccm_plain_len, Some(declared) if declared > 0) {
                    return Err(CipherError::new(CipherErrorCode::State));
                }
                let aad = self.aad.take().map(Buffered::into_vec).unwrap_or_default();
                let total = self.ccm_plain_len.unwrap_or(0);
                Box::new(CcmCore::new(
                    &self.key,
                    &self.iv,
                    &aad,
                    self.tag_len,
                    total,
                )?)
            }
        };
        if let Some(declared) = self.ccm_plain_len
            && core.total != declared
        {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        let computed = core.finish_tag(self.tag_len);
        self.tag = Some(Zeroizing::new(computed[..self.tag_len].to_vec()));
        Ok(Vec::new())
    }

    fn finalize_ccm(
        &mut self,
        input: Vec<u8>,
        aad: &[u8],
        encrypt: bool,
    ) -> Result<Vec<u8>, CipherError> {
        let (output, computed) =
            ccm_crypt(&self.key, &self.iv, aad, self.tag_len, &input, encrypt)?;
        // Hold recovered plaintext in a zeroizing buffer until the tag has
        // verified; on authentication failure it is wiped on drop and
        // never returned to the caller.
        let output = Zeroizing::new(output);
        if encrypt {
            self.tag = Some(Zeroizing::new(computed[..self.tag_len].to_vec()));
            let mut output = output;
            return Ok(std::mem::take(&mut *output));
        }
        let provided = self
            .tag
            .take()
            .ok_or_else(|| CipherError::new(CipherErrorCode::MissingTag))?;
        let expected = &computed[..self.tag_len];
        if !ct_eq(expected, provided.as_slice()) {
            return Err(CipherError::new(CipherErrorCode::Authentication));
        }
        let mut output = output;
        Ok(std::mem::take(&mut *output))
    }

    fn finalize_block(
        &mut self,
        core: &mut BlockCore,
        encrypt: bool,
    ) -> Result<Vec<u8>, CipherError> {
        let pending = self.pending.drain_front(self.pending.len());
        match core.mode {
            BlockMode::Ctr | BlockMode::Cfb | BlockMode::Ofb => Ok(Vec::new()),
            BlockMode::Cbc | BlockMode::Ecb => {
                if encrypt {
                    if self.padding {
                        let pad_len = 16 - pending.len();
                        let mut block = [0u8; 16];
                        block[..pending.len()].copy_from_slice(&pending);
                        block[pending.len()..].fill(pad_len as u8);
                        core.process_block(&mut block, true);
                        return Ok(block.to_vec());
                    }
                    if !pending.is_empty() {
                        return Err(CipherError::new(CipherErrorCode::Padding));
                    }
                    Ok(Vec::new())
                } else if self.padding {
                    if pending.len() != 16 {
                        return Err(CipherError::new(CipherErrorCode::Padding));
                    }
                    let mut block: [u8; 16] = pending[..16].try_into().unwrap_or_default();
                    core.process_block(&mut block, false);
                    // Constant-time PKCS#7 validation: scan all 16 bytes
                    // unconditionally with branchless masks; the loop count
                    // and branches never depend on pad_len.
                    let pad = u32::from(block[15]);
                    let pad_ok = u32::from((1..=16).contains(&pad));
                    let mut bad: u32 = 0;
                    for i in 0..16u32 {
                        let in_pad = u32::from(i.wrapping_add(pad) >= 16);
                        let diff = u32::from(block[i as usize] ^ (pad as u8));
                        bad |= diff.wrapping_mul(in_pad);
                    }
                    if pad_ok == 0 || bad != 0 {
                        block.zeroize();
                        return Err(CipherError::new(CipherErrorCode::Padding));
                    }
                    let pad_len = pad as usize;
                    let out = block[..16 - pad_len].to_vec();
                    block.zeroize();
                    Ok(out)
                } else {
                    // Padding was disabled after updates that held back the
                    // final block: decrypt any full held-back blocks before
                    // rejecting a trailing partial block.
                    let full = pending.len() & !15;
                    let mut out = Vec::with_capacity(full);
                    for chunk in pending[..full].as_chunks::<16>().0 {
                        let mut block = *chunk;
                        core.process_block(&mut block, false);
                        out.extend_from_slice(&block);
                    }
                    if pending.len() != full {
                        return Err(CipherError::new(CipherErrorCode::Padding));
                    }
                    Ok(out)
                }
            }
        }
    }
}

impl fmt::Debug for CipherState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CipherState")
            .field("algorithm", &self.algorithm)
            .field("direction", &self.direction)
            .field("stage", &self.stage)
            .field("key", &"[REDACTED]")
            .field("iv", &"[REDACTED]")
            .finish()
    }
}

/// Stateful AES-256-CBC / AES-256-GCM encryptor.
///
/// # Example
///
/// ```
/// use vaeljs_std::crypto::cipher::{CipherAlgorithm, Decryptor, Encryptor};
///
/// let key = [0x42u8; 32];
/// let iv = [0x11u8; 12];
/// let mut enc = Encryptor::new(CipherAlgorithm::Aes256Gcm, &key, &iv, false)?;
/// enc.set_aad(b"header".to_vec())?;
/// enc.update(b"hello ")?;
/// enc.update(b"world")?;
/// let ct = enc.finalize()?;
/// let tag = enc.auth_tag()?;
///
/// let mut dec = Decryptor::new(CipherAlgorithm::Aes256Gcm, &key, &iv, false)?;
/// dec.set_aad(b"header".to_vec())?;
/// dec.set_auth_tag(&tag)?;
/// dec.update(&ct)?;
/// assert_eq!(dec.finalize()?, b"hello world");
/// # Ok::<(), vaeljs_std::crypto::cipher::CipherError>(())
/// ```
pub struct Encryptor {
    state: CipherState,
    emitted: Buffered,
    invalidated: bool,
    _open: Option<OpenReservation>,
}

impl Encryptor {
    /// Create a standalone encryptor with default per-object limits.
    pub fn new(
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
    ) -> Result<Self, CipherError> {
        let budget = Arc::new(CipherBudget::default());
        let limits = CipherLimits::default();
        let state = CipherState::new(
            CipherDirection::Encrypt,
            algorithm,
            key,
            iv,
            padding,
            limits,
            Arc::clone(&budget),
        )?;
        Ok(Self {
            state,
            emitted: Buffered::new(budget, limits.max_input),
            invalidated: false,
            _open: None,
        })
    }

    /// Create an encryptor charged against a shared [`CipherBudget`].
    pub fn with_budget(
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        limits: CipherLimits,
        budget: Arc<CipherBudget>,
    ) -> Result<Self, CipherError> {
        let open = budget.reserve_open()?;
        let state = CipherState::new(
            CipherDirection::Encrypt,
            algorithm,
            key,
            iv,
            padding,
            limits,
            Arc::clone(&budget),
        )?;
        Ok(Self {
            state,
            emitted: Buffered::new(budget, limits.max_input),
            invalidated: false,
            _open: Some(open),
        })
    }

    /// Configured cipher algorithm.
    #[must_use]
    pub const fn algorithm(&self) -> CipherAlgorithm {
        self.state.algorithm()
    }

    /// Remaining input capacity in bytes.
    #[must_use]
    pub fn remaining_input(&self) -> usize {
        self.state.remaining_input()
    }

    /// Maximum associated data accepted in bytes.
    #[must_use]
    pub const fn max_aad(&self) -> usize {
        self.state.limits().max_aad
    }

    /// Buffer additional plaintext bytes. Emitted ciphertext is retained
    /// internally and returned whole by [`Self::finalize`].
    ///
    /// If the underlying state update fails, or the emitted bytes cannot
    /// be charged/retained within budget, this encryptor is permanently
    /// invalidated (and its retained output wiped): a half-advanced
    /// cipher can never silently produce truncated ciphertext on a
    /// later call.
    pub fn update(&mut self, data: &[u8]) -> Result<(), CipherError> {
        if self.invalidated {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        let emitted = Zeroizing::new(match self.state.update(data) {
            Ok(emitted) => emitted,
            Err(error) => {
                self.invalidated = true;
                self.emitted.clear();
                return Err(error);
            }
        });
        if let Err(error) = self.emitted.append(&emitted) {
            self.invalidated = true;
            self.emitted.clear();
            return Err(error);
        }
        Ok(())
    }

    /// Set GCM associated data once before any [`Self::update`] or [`Self::finalize`].
    pub fn set_aad(&mut self, aad: Vec<u8>) -> Result<(), CipherError> {
        self.state.set_aad(aad)
    }

    /// Enable or disable PKCS#7 padding for AES-256-CBC.
    pub fn set_auto_padding(&mut self, padding: bool) -> Result<(), CipherError> {
        self.state.set_padding(padding)
    }

    /// Finalize encryption and return the full ciphertext. Retained output
    /// is released (and wiped on error) either way.
    pub fn finalize(&mut self) -> Result<Vec<u8>, CipherError> {
        if self.invalidated {
            self.emitted.clear();
            return Err(CipherError::new(CipherErrorCode::State));
        }
        match self.state.finalize() {
            Ok(tail) => {
                let budget = Arc::clone(&self.emitted.budget);
                let max = self.emitted.max;
                let taken =
                    std::mem::replace(&mut self.emitted, Buffered::new(Arc::clone(&budget), max));
                let mut all = taken.into_vec();
                all.extend(tail);
                Ok(all)
            }
            Err(error) => {
                self.emitted.clear();
                Err(error)
            }
        }
    }

    /// Return the 16-byte GCM authentication tag after [`Self::finalize`].
    pub fn auth_tag(&self) -> Result<[u8; TAG_LEN], CipherError> {
        let tag = self.state.auth_tag()?;
        let mut out = [0u8; TAG_LEN];
        if tag.len() == TAG_LEN {
            out.copy_from_slice(&tag);
            Ok(out)
        } else {
            Err(CipherError::new(CipherErrorCode::Internal))
        }
    }
}

impl fmt::Debug for Encryptor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Encryptor")
            .field("state", &self.state)
            .finish()
    }
}

/// Stateful AES-256-CBC / AES-256-GCM decryptor.
pub struct Decryptor {
    state: CipherState,
    emitted: Buffered,
    invalidated: bool,
    _open: Option<OpenReservation>,
}

impl Decryptor {
    /// Create a standalone decryptor with default per-object limits.
    pub fn new(
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
    ) -> Result<Self, CipherError> {
        let budget = Arc::new(CipherBudget::default());
        let limits = CipherLimits::default();
        let state = CipherState::new(
            CipherDirection::Decrypt,
            algorithm,
            key,
            iv,
            padding,
            limits,
            Arc::clone(&budget),
        )?;
        Ok(Self {
            state,
            emitted: Buffered::new(budget, limits.max_input),
            invalidated: false,
            _open: None,
        })
    }

    /// Create a decryptor charged against a shared [`CipherBudget`].
    pub fn with_budget(
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        limits: CipherLimits,
        budget: Arc<CipherBudget>,
    ) -> Result<Self, CipherError> {
        let open = budget.reserve_open()?;
        let state = CipherState::new(
            CipherDirection::Decrypt,
            algorithm,
            key,
            iv,
            padding,
            limits,
            Arc::clone(&budget),
        )?;
        Ok(Self {
            state,
            emitted: Buffered::new(budget, limits.max_input),
            invalidated: false,
            _open: Some(open),
        })
    }

    /// Configured cipher algorithm.
    #[must_use]
    pub const fn algorithm(&self) -> CipherAlgorithm {
        self.state.algorithm()
    }

    /// Remaining input capacity in bytes.
    #[must_use]
    pub fn remaining_input(&self) -> usize {
        self.state.remaining_input()
    }

    /// Maximum associated data accepted in bytes.
    #[must_use]
    pub const fn max_aad(&self) -> usize {
        self.state.limits().max_aad
    }

    /// Buffer additional ciphertext bytes. Emitted plaintext is retained
    /// internally and returned whole by [`Self::finalize`].
    ///
    /// If the underlying state update fails, or the emitted bytes cannot
    /// be charged/retained within budget, this decryptor is permanently
    /// invalidated (and its retained output wiped): a half-advanced
    /// cipher can never silently produce truncated plaintext on a
    /// later call.
    pub fn update(&mut self, data: &[u8]) -> Result<(), CipherError> {
        if self.invalidated {
            return Err(CipherError::new(CipherErrorCode::State));
        }
        let emitted = Zeroizing::new(match self.state.update(data) {
            Ok(emitted) => emitted,
            Err(error) => {
                self.invalidated = true;
                self.emitted.clear();
                return Err(error);
            }
        });
        if let Err(error) = self.emitted.append(&emitted) {
            self.invalidated = true;
            self.emitted.clear();
            return Err(error);
        }
        Ok(())
    }

    /// Set GCM associated data once before any [`Self::update`] or [`Self::finalize`].
    pub fn set_aad(&mut self, aad: Vec<u8>) -> Result<(), CipherError> {
        self.state.set_aad(aad)
    }

    /// Set the 16-byte GCM authentication tag before [`Self::finalize`].
    pub fn set_auth_tag(&mut self, tag: &[u8]) -> Result<(), CipherError> {
        self.state.set_tag(tag)
    }

    /// Enable or disable PKCS#7 padding for AES-256-CBC.
    pub fn set_auto_padding(&mut self, padding: bool) -> Result<(), CipherError> {
        self.state.set_padding(padding)
    }

    /// Finalize decryption and return the full verified plaintext.
    /// Retained output is released (and wiped on error) either way, so
    /// unauthenticated plaintext is never retained after a failed tag.
    pub fn finalize(&mut self) -> Result<Vec<u8>, CipherError> {
        if self.invalidated {
            self.emitted.clear();
            return Err(CipherError::new(CipherErrorCode::State));
        }
        match self.state.finalize() {
            Ok(tail) => {
                let budget = Arc::clone(&self.emitted.budget);
                let max = self.emitted.max;
                let taken =
                    std::mem::replace(&mut self.emitted, Buffered::new(Arc::clone(&budget), max));
                let mut all = taken.into_vec();
                all.extend(tail);
                Ok(all)
            }
            Err(error) => {
                self.invalidated = true;
                self.emitted.clear();
                Err(error)
            }
        }
    }
}

impl fmt::Debug for Decryptor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Decryptor")
            .field("state", &self.state)
            .finish()
    }
}

struct CipherEntry {
    state: CipherState,
    _open: OpenReservation,
}

/// Engine-neutral bounded table of open [`CipherState`] handles.
///
/// Enforces [`MAX_OPEN_CIPHERS`] and [`MAX_OPEN_CIPHER_BYTES`] across all open
/// handles in the table without depending on a specific JS engine's resource
/// table.
pub struct CipherTable {
    budget: Arc<CipherBudget>,
    limits: CipherLimits,
    entries: HashMap<u32, CipherEntry>,
    next_id: u32,
}

impl Default for CipherTable {
    fn default() -> Self {
        Self::new(CipherLimits::default(), Arc::new(CipherBudget::default()))
    }
}

impl CipherTable {
    /// Create a table with explicit per-object `limits` and shared `budget`.
    #[must_use]
    pub fn new(limits: CipherLimits, budget: Arc<CipherBudget>) -> Self {
        Self {
            budget,
            limits,
            entries: HashMap::new(),
            next_id: 1,
        }
    }

    /// Number of currently open cipher handles.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no cipher handles are currently open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Create and insert a new cipher handle, returning its unique `u32` ID.
    pub fn create(
        &mut self,
        direction: CipherDirection,
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
    ) -> Result<u32, CipherError> {
        self.create_symmetric(direction, algorithm.into(), key, iv, padding)
    }

    /// Create and insert a new cipher handle with the default 16-byte tag.
    pub fn create_symmetric(
        &mut self,
        direction: CipherDirection,
        algorithm: SymmetricAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
    ) -> Result<u32, CipherError> {
        self.create_symmetric_with_tag_len(direction, algorithm, key, iv, padding, TAG_LEN)
    }

    /// Create and insert a new cipher handle with an explicit AEAD tag length.
    pub fn create_symmetric_with_tag_len(
        &mut self,
        direction: CipherDirection,
        algorithm: SymmetricAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        tag_len: usize,
    ) -> Result<u32, CipherError> {
        let open = self.budget.reserve_open()?;
        let state = CipherState::new_symmetric_with_tag_len(
            direction,
            algorithm,
            key,
            iv,
            padding,
            self.limits,
            Arc::clone(&self.budget),
            tag_len,
        )?;
        let id = self.allocate_id()?;
        self.entries.insert(id, CipherEntry { state, _open: open });
        Ok(id)
    }

    fn allocate_id(&mut self) -> Result<u32, CipherError> {
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 {
                self.next_id = 1;
            }
            if candidate != 0 && !self.entries.contains_key(&candidate) {
                return Ok(candidate);
            }
            if self.next_id == start {
                return Err(CipherError::new(CipherErrorCode::TooManyObjects));
            }
        }
    }

    /// Borrow the [`CipherState`] for `id`, or fail with [`CipherErrorCode::Closed`].
    pub fn get(&self, id: u32) -> Result<&CipherState, CipherError> {
        self.entries
            .get(&id)
            .map(|entry| &entry.state)
            .ok_or_else(|| CipherError::new(CipherErrorCode::Closed))
    }

    /// Mutably borrow the [`CipherState`] for `id`, or fail with
    /// [`CipherErrorCode::Closed`].
    pub fn get_mut(&mut self, id: u32) -> Result<&mut CipherState, CipherError> {
        self.entries
            .get_mut(&id)
            .map(|entry| &mut entry.state)
            .ok_or_else(|| CipherError::new(CipherErrorCode::Closed))
    }

    /// Shared budget all handles in this table charge against.
    #[must_use]
    pub fn budget(&self) -> Arc<CipherBudget> {
        Arc::clone(&self.budget)
    }

    /// Close and release `id`. Idempotent: closing an already-closed ID is a no-op.
    pub fn close(&mut self, id: u32) {
        self.entries.remove(&id);
    }
}

/// CBC encryption with PKCS#7 padding or a strict no-padding mode.
pub fn cbc_encrypt(
    key: &[u8],
    iv: &[u8],
    padding: bool,
    plaintext: &[u8],
) -> Result<Vec<u8>, CipherError> {
    if key.len() != KEY_LEN {
        return Err(CipherError::new(CipherErrorCode::Key));
    }
    if iv.len() != CBC_IV_LEN {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    let cipher = cbc::Encryptor::<aes::Aes256>::new_from_slices(key, iv)
        .map_err(|_| CipherError::new(CipherErrorCode::Key))?;
    if !padding && !plaintext.len().is_multiple_of(CBC_IV_LEN) {
        return Err(CipherError::new(CipherErrorCode::Padding));
    }
    let output_len = if padding {
        ((plaintext.len() / CBC_IV_LEN) + 1)
            .checked_mul(CBC_IV_LEN)
            .ok_or_else(|| CipherError::new(CipherErrorCode::Limit))?
    } else {
        plaintext.len()
    };
    let mut output = Vec::new();
    output
        .try_reserve_exact(output_len)
        .map_err(|_| CipherError::new(CipherErrorCode::Limit))?;
    output.resize(output_len, 0);
    let produced = if padding {
        cipher.encrypt_padded_b2b::<Pkcs7>(plaintext, &mut output)
    } else {
        cipher.encrypt_padded_b2b::<NoPadding>(plaintext, &mut output)
    }
    .map_err(|_| CipherError::new(CipherErrorCode::Padding))?;
    let length = produced.len();
    output.truncate(length);
    Ok(output)
}

/// CBC decryption with strict PKCS#7 removal or no padding.
pub fn cbc_decrypt(
    key: &[u8],
    iv: &[u8],
    padding: bool,
    ciphertext: &[u8],
) -> Result<Vec<u8>, CipherError> {
    if key.len() != KEY_LEN {
        return Err(CipherError::new(CipherErrorCode::Key));
    }
    if iv.len() != CBC_IV_LEN {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    if !ciphertext.len().is_multiple_of(CBC_IV_LEN) {
        return Err(CipherError::new(CipherErrorCode::Padding));
    }
    if ciphertext.is_empty() {
        return if padding {
            Err(CipherError::new(CipherErrorCode::Padding))
        } else {
            Ok(Vec::new())
        };
    }
    let cipher = cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv)
        .map_err(|_| CipherError::new(CipherErrorCode::Key))?;
    let mut output = Zeroizing::new(Vec::new());
    output
        .try_reserve_exact(ciphertext.len())
        .map_err(|_| CipherError::new(CipherErrorCode::Limit))?;
    output.resize(ciphertext.len(), 0);
    let produced = if padding {
        cipher.decrypt_padded_b2b::<Pkcs7>(ciphertext, &mut output)
    } else {
        cipher.decrypt_padded_b2b::<NoPadding>(ciphertext, &mut output)
    }
    .map_err(|_| CipherError::new(CipherErrorCode::Padding))?;
    let length = produced.len();
    output.truncate(length);
    Ok(std::mem::take(&mut *output))
}

/// One-shot detached AES-256-GCM encryption (12-byte nonce, 16-byte tag).
pub fn gcm_encrypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    plaintext: Vec<u8>,
) -> Result<(Vec<u8>, [u8; TAG_LEN]), CipherError> {
    if key.len() != KEY_LEN {
        return Err(CipherError::new(CipherErrorCode::Key));
    }
    if nonce.len() != GCM_IV_LEN {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    let result = cipher_encrypt(
        SymmetricAlgorithm::Aes256Gcm,
        key,
        nonce,
        Some(aad),
        false,
        &plaintext,
    )?;
    let tag = result
        .tag
        .ok_or_else(|| CipherError::new(CipherErrorCode::Internal))?;
    Ok((result.ciphertext, tag))
}

/// One-shot detached AES-256-GCM decryption (12-byte nonce, 16-byte tag).
pub fn gcm_decrypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    ciphertext: Vec<u8>,
    tag: &[u8; TAG_LEN],
) -> Result<Vec<u8>, CipherError> {
    if key.len() != KEY_LEN {
        return Err(CipherError::new(CipherErrorCode::Key));
    }
    if nonce.len() != GCM_IV_LEN {
        return Err(CipherError::new(CipherErrorCode::Iv));
    }
    cipher_decrypt(
        SymmetricAlgorithm::Aes256Gcm,
        key,
        nonce,
        Some(aad),
        Some(tag),
        false,
        &ciphertext,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex(value: &str) -> Vec<u8> {
        assert_eq!(value.len() % 2, 0, "hex length");
        (0..value.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
            .collect()
    }

    fn encode_hex(bytes: &[u8]) -> String {
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            text.push_str(&format!("{byte:02x}"));
        }
        text
    }

    fn budget() -> Arc<CipherBudget> {
        Arc::new(CipherBudget::default())
    }

    fn state(
        direction: CipherDirection,
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
    ) -> CipherState {
        CipherState::new(
            direction,
            algorithm,
            key,
            iv,
            padding,
            CipherLimits::default(),
            budget(),
        )
        .expect("valid state")
    }

    fn state_with_budget(
        direction: CipherDirection,
        algorithm: CipherAlgorithm,
        key: &[u8],
        iv: &[u8],
        padding: bool,
        limits: CipherLimits,
        budget: Arc<CipherBudget>,
    ) -> CipherState {
        CipherState::new(direction, algorithm, key, iv, padding, limits, budget)
            .expect("valid state")
    }

    fn tag_array(value: &[u8]) -> [u8; TAG_LEN] {
        value.try_into().expect("16-byte tag")
    }

    const NIST_CBC_KEY: &str = "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4";
    const NIST_CBC_IV: &str = "000102030405060708090a0b0c0d0e0f";
    const NIST_CBC_PLAINTEXT: &str = concat!(
        "6bc1bee22e409f96e93d7e117393172a",
        "ae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52ef",
        "f69f2445df4f9b17ad2b417be66c3710",
    );
    const NIST_CBC_CIPHERTEXT: &str = concat!(
        "f58c4c04d6e5f1ba779eabfb5f7bfbd6",
        "9cfc4e967edb808d679f777bc6702c7d",
        "39f23369a9d9bacfa530e26304231461",
        "b2eb05e2c39be9fcda6c19078c6a9d1b",
    );

    const NIST_GCM_KEY: &str = "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308";
    const NIST_GCM_NONCE: &str = "cafebabefacedbaddecaf888";
    const NIST_GCM_AAD: &str = "feedfacedeadbeeffeedfacedeadbeefabaddad2";
    const NIST_GCM_PLAINTEXT: &str = concat!(
        "d9313225f88406e5a55909c5aff5269a",
        "86a7a9531534f7da2e4c303d8a318a72",
        "1c3c0c95956809532fcf0e2449a6b525",
        "b16aedf5aa0de657ba637b39",
    );
    const NIST_GCM_CIPHERTEXT: &str = concat!(
        "522dc1f099567d07f47f37a32a84427d",
        "643a8cdcbfe5c0c97598a2bd2555d1aa",
        "8cb08e48590dbb3da7b08b1056828838",
        "c5f61e6393ba7a0abcc9f662",
    );
    const NIST_GCM_TAG: &str = "76fc6ece0f4e1768cddf8853bb2d551b";

    const NODE_CBC_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const NODE_CBC_IV: &str = "101112131415161718191a1b1c1d1e1f";
    const NODE_CBC_PLAINTEXT: &str = "6e656f6a73206369706865722063626320696e7465726f70";
    const NODE_CBC_CIPHERTEXT: &str =
        "5226084e220371598b38cb20eaa1b85c2ff1b252517261b6f0054232236daa85";

    const NODE_GCM_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const NODE_GCM_IV: &str = "a1b2c3d4e5f60718293a4b5c";
    const NODE_GCM_AAD: &str = "6e656f6a732d6369706865722d636f6e74657874";
    const NODE_GCM_PLAINTEXT: &str = "6e656f6a73206369706865722067636d20696e7465726f70";
    const NODE_GCM_CIPHERTEXT: &str = "6c430e93ec1204a1c46d5cf416133f6de7b2cdaa473a24a1";
    const NODE_GCM_TAG: &str = "9ea6507bfbc87455b1f24edc000cc662";

    // Unit test: published NIST SP 800-38A CBC test vector.
    #[test]
    fn published_nist_cbc_vector_matches_both_directions() {
        let key = decode_hex(NIST_CBC_KEY);
        let iv = decode_hex(NIST_CBC_IV);
        let plaintext = decode_hex(NIST_CBC_PLAINTEXT);
        let expected = decode_hex(NIST_CBC_CIPHERTEXT);

        let ciphertext = cbc_encrypt(&key, &iv, false, &plaintext).unwrap();
        assert_eq!(encode_hex(&ciphertext), NIST_CBC_CIPHERTEXT);
        let recovered = cbc_decrypt(&key, &iv, false, &expected).unwrap();
        assert_eq!(recovered, plaintext);
    }

    // Unit test: published NIST GCM test vector.
    #[test]
    fn published_nist_gcm_vector_matches_both_directions() {
        let key = decode_hex(NIST_GCM_KEY);
        let nonce = decode_hex(NIST_GCM_NONCE);
        let aad = decode_hex(NIST_GCM_AAD);
        let plaintext = decode_hex(NIST_GCM_PLAINTEXT);
        let expected = decode_hex(NIST_GCM_CIPHERTEXT);
        let expected_tag = tag_array(&decode_hex(NIST_GCM_TAG));

        let (ciphertext, tag) = gcm_encrypt(&key, &nonce, &aad, plaintext.clone()).unwrap();
        assert_eq!(encode_hex(&ciphertext), NIST_GCM_CIPHERTEXT);
        assert_eq!(encode_hex(&tag), NIST_GCM_TAG);
        assert_eq!(
            gcm_decrypt(&key, &nonce, &aad, expected, &expected_tag).unwrap(),
            plaintext
        );
    }

    // Unit test: NIST SP 800-38D AES-256-GCM Case 13 (empty plaintext + empty AAD).
    #[test]
    fn published_nist_gcm_case_13_empty_matches() {
        let key = [0u8; KEY_LEN];
        let nonce = [0u8; GCM_IV_LEN];
        let expected_tag_hex = "530f8afbc74536b9a963b4f1c4cb738b";
        let expected_tag = tag_array(&decode_hex(expected_tag_hex));

        let (ciphertext, tag) = gcm_encrypt(&key, &nonce, &[], Vec::new()).unwrap();
        assert!(ciphertext.is_empty());
        assert_eq!(encode_hex(&tag), expected_tag_hex);
        assert!(
            gcm_decrypt(&key, &nonce, &[], Vec::new(), &expected_tag)
                .unwrap()
                .is_empty()
        );

        // Stateful Encryptor / Decryptor with omitted and explicit empty AAD / update.
        for (explicit_empty_aad, explicit_empty_update) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let mut enc = Encryptor::new(CipherAlgorithm::Aes256Gcm, &key, &nonce, false).unwrap();
            if explicit_empty_aad {
                enc.set_aad(Vec::new()).unwrap();
            }
            if explicit_empty_update {
                enc.update(&[]).unwrap();
            }
            assert!(enc.finalize().unwrap().is_empty());
            assert_eq!(encode_hex(&enc.auth_tag().unwrap()), expected_tag_hex);

            let mut dec = Decryptor::new(CipherAlgorithm::Aes256Gcm, &key, &nonce, false).unwrap();
            if explicit_empty_aad {
                dec.set_aad(Vec::new()).unwrap();
            }
            dec.set_auth_tag(&expected_tag).unwrap();
            if explicit_empty_update {
                dec.update(&[]).unwrap();
            }
            assert!(dec.finalize().unwrap().is_empty());
        }
    }

    // Unit test: AES-256-CBC PKCS#7 boundary KATs (0, 15, 16, 17 bytes) and multi-update streaming.
    #[test]
    fn aes_cbc_pkcs7_boundary_kats_and_streaming_updates_match() {
        let key = decode_hex(NIST_CBC_KEY);
        let iv = decode_hex(NIST_CBC_IV);
        let boundaries: [(usize, &str); 4] = [
            (0, "7e9248e5d829ca7593f0c549db2f5b8c"),
            (15, "f989480d3e67623eef67835cdb1310a8"),
            (
                16,
                "258816364f93d7b76b41e61b20f00beb3d12ec3e531c65fff9bc53684adda0ff",
            ),
            (
                17,
                "258816364f93d7b76b41e61b20f00bebfde699989fb7d8d94ccf51ec3f19ba53",
            ),
        ];

        for (len, expected_hex) in boundaries {
            let plaintext: Vec<u8> = (1..=len as u8).collect();
            let expected_ct = decode_hex(expected_hex);

            let ct = cbc_encrypt(&key, &iv, true, &plaintext).unwrap();
            assert_eq!(encode_hex(&ct), expected_hex, "cbc_encrypt len={len}");
            assert_eq!(
                cbc_decrypt(&key, &iv, true, &expected_ct).unwrap(),
                plaintext,
                "cbc_decrypt len={len}"
            );

            // Multi-update streaming across unaligned chunk sizes (empty, 1, 7, 9, rest).
            let mut enc = Encryptor::new(CipherAlgorithm::Aes256Cbc, &key, &iv, true).unwrap();
            let mut dec = Decryptor::new(CipherAlgorithm::Aes256Cbc, &key, &iv, true).unwrap();
            let mut offset = 0usize;
            for step in [0usize, 1, 7, 9] {
                let end = (offset + step).min(plaintext.len());
                enc.update(&plaintext[offset..end]).unwrap();
                offset = end;
            }
            if offset < plaintext.len() {
                enc.update(&plaintext[offset..]).unwrap();
            }
            let streamed_ct = enc.finalize().unwrap();
            assert_eq!(streamed_ct, expected_ct, "streamed cbc len={len}");

            let mut ct_offset = 0usize;
            for step in [0usize, 3, 13, 5] {
                let end = (ct_offset + step).min(streamed_ct.len());
                dec.update(&streamed_ct[ct_offset..end]).unwrap();
                ct_offset = end;
            }
            if ct_offset < streamed_ct.len() {
                dec.update(&streamed_ct[ct_offset..]).unwrap();
            }
            assert_eq!(
                dec.finalize().unwrap(),
                plaintext,
                "streamed cbc dec len={len}"
            );
        }
    }

    // Unit test: multi-update streaming alignment across AES-256-CBC (no padding) and AES-256-GCM.
    #[test]
    fn multi_update_streaming_matches_nist_single_shot_vectors() {
        // NIST SP 800-38A CBC (64 bytes, no padding) fed in awkward 0/1/15/17/13/18-byte chunks.
        let cbc_key = decode_hex(NIST_CBC_KEY);
        let cbc_iv = decode_hex(NIST_CBC_IV);
        let cbc_pt = decode_hex(NIST_CBC_PLAINTEXT);
        let cbc_ct = decode_hex(NIST_CBC_CIPHERTEXT);

        let mut cbc_enc =
            Encryptor::new(CipherAlgorithm::Aes256Cbc, &cbc_key, &cbc_iv, false).unwrap();
        let mut cbc_dec =
            Decryptor::new(CipherAlgorithm::Aes256Cbc, &cbc_key, &cbc_iv, false).unwrap();
        for (start, end) in [(0, 0), (0, 1), (1, 16), (16, 33), (33, 46), (46, 64)] {
            cbc_enc.update(&cbc_pt[start..end]).unwrap();
            cbc_dec.update(&cbc_ct[start..end]).unwrap();
        }
        assert_eq!(cbc_enc.finalize().unwrap(), cbc_ct);
        assert_eq!(cbc_dec.finalize().unwrap(), cbc_pt);

        // NIST SP 800-38D GCM Case 16 (60 bytes + 20-byte AAD) fed in unaligned chunks.
        let gcm_key = decode_hex(NIST_GCM_KEY);
        let gcm_nonce = decode_hex(NIST_GCM_NONCE);
        let gcm_aad = decode_hex(NIST_GCM_AAD);
        let gcm_pt = decode_hex(NIST_GCM_PLAINTEXT);
        let gcm_ct = decode_hex(NIST_GCM_CIPHERTEXT);
        let gcm_tag = decode_hex(NIST_GCM_TAG);

        let mut gcm_enc =
            Encryptor::new(CipherAlgorithm::Aes256Gcm, &gcm_key, &gcm_nonce, false).unwrap();
        gcm_enc.set_aad(gcm_aad.clone()).unwrap();
        let mut gcm_dec =
            Decryptor::new(CipherAlgorithm::Aes256Gcm, &gcm_key, &gcm_nonce, false).unwrap();
        gcm_dec.set_aad(gcm_aad).unwrap();
        gcm_dec.set_auth_tag(&gcm_tag).unwrap();

        for (start, end) in [(0, 0), (0, 5), (5, 16), (16, 31), (31, 32), (32, 60)] {
            gcm_enc.update(&gcm_pt[start..end]).unwrap();
            gcm_dec.update(&gcm_ct[start..end]).unwrap();
        }
        assert_eq!(gcm_enc.finalize().unwrap(), gcm_ct);
        assert_eq!(gcm_enc.auth_tag().unwrap().as_slice(), gcm_tag.as_slice());
        assert_eq!(gcm_dec.finalize().unwrap(), gcm_pt);
    }

    // Unit test: Node/OpenSSL CBC interop fixture.
    #[test]
    fn node_cbc_fixture_matches_through_the_state() {
        let key = decode_hex(NODE_CBC_KEY);
        let iv = decode_hex(NODE_CBC_IV);
        let plaintext = decode_hex(NODE_CBC_PLAINTEXT);

        let mut encrypt = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Cbc,
            &key,
            &iv,
            true,
        );
        let mut ciphertext = encrypt.update(&plaintext).unwrap();
        ciphertext.extend(encrypt.finalize().unwrap());
        assert_eq!(encode_hex(&ciphertext), NODE_CBC_CIPHERTEXT);

        let mut decrypt = state(
            CipherDirection::Decrypt,
            CipherAlgorithm::Aes256Cbc,
            &key,
            &iv,
            true,
        );
        let mut recovered = decrypt.update(&ciphertext).unwrap();
        recovered.extend(decrypt.finalize().unwrap());
        assert_eq!(recovered, plaintext);
    }

    // Unit test: Node/OpenSSL GCM interop fixture.
    #[test]
    fn node_gcm_fixture_matches_through_the_state() {
        let key = decode_hex(NODE_GCM_KEY);
        let iv = decode_hex(NODE_GCM_IV);
        let aad = decode_hex(NODE_GCM_AAD);
        let plaintext = decode_hex(NODE_GCM_PLAINTEXT);
        let expected_tag = decode_hex(NODE_GCM_TAG);

        let mut encrypt = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
        );
        encrypt.set_aad(aad.clone()).unwrap();
        let mut ciphertext = encrypt.update(&plaintext).unwrap();
        ciphertext.extend(encrypt.finalize().unwrap());
        assert_eq!(encode_hex(&ciphertext), NODE_GCM_CIPHERTEXT);
        assert_eq!(encode_hex(&encrypt.auth_tag().unwrap()), NODE_GCM_TAG);

        let mut decrypt = state(
            CipherDirection::Decrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
        );
        decrypt.set_aad(aad).unwrap();
        decrypt.set_tag(&expected_tag).unwrap();
        let mut recovered = decrypt.update(&ciphertext).unwrap();
        recovered.extend(decrypt.finalize().unwrap());
        assert_eq!(recovered, plaintext);
    }

    // Unit test: codec padding validation and no-padding bounds.
    #[test]
    fn cbc_padding_is_strict_and_padding_can_be_disabled() {
        let key = [0x31u8; KEY_LEN];
        let iv = [0x32u8; CBC_IV_LEN];

        let ciphertext = cbc_encrypt(&key, &iv, true, &[]).unwrap();
        assert_eq!(ciphertext.len(), CBC_IV_LEN);
        assert!(
            cbc_decrypt(&key, &iv, true, &ciphertext)
                .unwrap()
                .is_empty()
        );
        assert!(cbc_encrypt(&key, &iv, false, &[]).unwrap().is_empty());
        assert!(cbc_decrypt(&key, &iv, false, &[]).unwrap().is_empty());

        assert_eq!(
            cbc_encrypt(&key, &iv, false, &[0u8; 15])
                .unwrap_err()
                .code(),
            CipherErrorCode::Padding
        );
        assert_eq!(
            cbc_decrypt(&key, &iv, false, &[0u8; 15])
                .unwrap_err()
                .code(),
            CipherErrorCode::Padding
        );
        assert_eq!(
            cbc_decrypt(&key, &iv, true, &[]).unwrap_err().code(),
            CipherErrorCode::Padding
        );

        let block = [0x41u8; CBC_IV_LEN];
        let ciphertext = cbc_encrypt(&key, &iv, false, &block).unwrap();
        assert_eq!(
            cbc_decrypt(&key, &iv, true, &ciphertext)
                .unwrap_err()
                .code(),
            CipherErrorCode::Padding
        );

        let ciphertext = cbc_encrypt(&key, &iv, true, &block).unwrap();
        let mut tampered = ciphertext;
        let last = tampered.len() - 1;
        tampered[last] ^= 0x80;
        assert_eq!(
            cbc_decrypt(&key, &iv, true, &tampered).unwrap_err().code(),
            CipherErrorCode::Padding
        );
    }

    // Unit test: codec tag/AAD/key/nonce mismatch detection.
    #[test]
    fn gcm_rejects_bad_tags_keys_nonces_and_aad() {
        let key = decode_hex(NODE_GCM_KEY);
        let iv = decode_hex(NODE_GCM_IV);
        let aad = decode_hex(NODE_GCM_AAD);
        let ciphertext = decode_hex(NODE_GCM_CIPHERTEXT);
        let tag = tag_array(&decode_hex(NODE_GCM_TAG));

        let mut bad_tag = tag;
        bad_tag[0] ^= 1;
        assert_eq!(
            gcm_decrypt(&key, &iv, &aad, ciphertext.clone(), &bad_tag)
                .unwrap_err()
                .code(),
            CipherErrorCode::Authentication
        );
        assert_eq!(
            gcm_decrypt(&key, &iv, b"other", ciphertext.clone(), &tag)
                .unwrap_err()
                .code(),
            CipherErrorCode::Authentication
        );
        let mut wrong_nonce = iv.clone();
        wrong_nonce[0] ^= 1;
        assert_eq!(
            gcm_decrypt(&key, &wrong_nonce, &aad, ciphertext.clone(), &tag)
                .unwrap_err()
                .code(),
            CipherErrorCode::Authentication
        );
        let mut wrong_key = key.clone();
        wrong_key[0] ^= 1;
        assert_eq!(
            gcm_decrypt(&wrong_key, &iv, &aad, ciphertext.clone(), &tag)
                .unwrap_err()
                .code(),
            CipherErrorCode::Authentication
        );
        let mut tampered = ciphertext;
        tampered[0] ^= 1;
        assert_eq!(
            gcm_decrypt(&key, &iv, &aad, tampered, &tag)
                .unwrap_err()
                .code(),
            CipherErrorCode::Authentication
        );
    }

    // Unit test: state machine enforcement for GCM tags.
    #[test]
    fn gcm_requires_a_tag_before_final_and_never_returns_plaintext_from_update() {
        let key = [0x41u8; KEY_LEN];
        let iv = [0x42u8; GCM_IV_LEN];
        let mut decrypt = state(
            CipherDirection::Decrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
        );
        decrypt.update(&[0u8; 16]).unwrap();
        assert_eq!(
            decrypt.finalize().unwrap_err().code(),
            CipherErrorCode::MissingTag
        );

        let mut encrypt = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
        );
        encrypt.update(&[0u8; 16]).unwrap();
        assert_eq!(
            encrypt.auth_tag().unwrap_err().code(),
            CipherErrorCode::State
        );
        encrypt.finalize().unwrap();
        assert!(encrypt.auth_tag().is_ok());
    }

    // Unit test: state machine ordering guards.
    #[test]
    fn lifecycle_rejects_out_of_order_operations() {
        let key = [0x51u8; KEY_LEN];
        let iv = [0x52u8; GCM_IV_LEN];
        let mut encrypt = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
        );
        encrypt.update(b"payload").unwrap();
        encrypt.finalize().unwrap();
        assert_eq!(
            encrypt.update(b"later").unwrap_err().code(),
            CipherErrorCode::State
        );
        assert_eq!(
            encrypt.finalize().unwrap_err().code(),
            CipherErrorCode::State
        );
        assert_eq!(
            encrypt.set_aad(Vec::new()).unwrap_err().code(),
            CipherErrorCode::State
        );

        let mut decrypt = state(
            CipherDirection::Decrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
        );
        decrypt.set_aad(Vec::new()).unwrap();
        assert_eq!(
            decrypt.set_aad(Vec::new()).unwrap_err().code(),
            CipherErrorCode::State
        );
        decrypt.update(b"ciphertext").unwrap();
        assert_eq!(
            decrypt.set_aad(Vec::new()).unwrap_err().code(),
            CipherErrorCode::State
        );
        let mut tag = [0u8; TAG_LEN];
        tag[0] = 1;
        decrypt.set_tag(&tag).unwrap();
        assert_eq!(
            decrypt.set_tag(&tag).unwrap_err().code(),
            CipherErrorCode::State
        );
    }

    // Unit test: algorithm/direction unsupported method checks.
    #[test]
    fn unsupported_operations_are_reported_for_the_algorithm() {
        let key = [0x61u8; KEY_LEN];
        let cbc_iv = [0x62u8; CBC_IV_LEN];
        let gcm_iv = [0x63u8; GCM_IV_LEN];

        let mut cbc = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Cbc,
            &key,
            &cbc_iv,
            true,
        );
        assert_eq!(
            cbc.set_aad(Vec::new()).unwrap_err().code(),
            CipherErrorCode::Unsupported
        );

        let mut gcm = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &gcm_iv,
            false,
        );
        assert_eq!(
            gcm.set_padding(false).unwrap_err().code(),
            CipherErrorCode::Unsupported
        );

        let decrypt = state(
            CipherDirection::Decrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &gcm_iv,
            false,
        );
        assert_eq!(
            decrypt.auth_tag().unwrap_err().code(),
            CipherErrorCode::Unsupported
        );
    }

    // Unit test: per-object bounds check.
    #[test]
    fn per_object_limits_are_checked_before_buffering() {
        let limits = CipherLimits {
            max_input: 4,
            max_aad: 2,
        };
        let key = [0x71u8; KEY_LEN];
        let iv = [0x72u8; GCM_IV_LEN];
        let mut cipher = state_with_budget(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
            limits,
            budget(),
        );
        cipher.set_aad(vec![1, 2]).unwrap();
        cipher.update(&[1, 2, 3, 4]).unwrap();
        assert_eq!(
            cipher.update(&[5]).unwrap_err().code(),
            CipherErrorCode::Limit
        );
        assert_eq!(cipher.remaining_input(), 0);

        let mut other = state_with_budget(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
            limits,
            budget(),
        );
        assert_eq!(
            other.set_aad(vec![1, 2, 3]).unwrap_err().code(),
            CipherErrorCode::Limit
        );
    }

    // Unit test: aggregate budget and open-object cap checks.
    #[test]
    fn aggregate_and_open_budgets_are_enforced() {
        let shared = Arc::new(CipherBudget::with_limits(2, 4));
        let key: [u8; KEY_LEN] = std::array::from_fn(|_| 0x81);
        // CBC buffers a partial block, so buffered bytes stay charged to
        // the aggregate budget (streaming AEAD output is emitted at once).
        let iv: [u8; CBC_IV_LEN] = std::array::from_fn(|_| 0x82);
        let limits = CipherLimits {
            max_input: 64,
            max_aad: 64,
        };
        let mut first = state_with_budget(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Cbc,
            &key,
            &iv,
            false,
            limits,
            Arc::clone(&shared),
        );
        first.update(&[1, 2, 3, 4]).unwrap();
        let mut second = state_with_budget(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Cbc,
            &key,
            &iv,
            false,
            limits,
            Arc::clone(&shared),
        );
        assert_eq!(
            second.update(&[5]).unwrap_err().code(),
            CipherErrorCode::Busy
        );
        drop(first);
        second.update(&[5]).unwrap();

        let small = Arc::new(CipherBudget::with_limits(1, 16));
        let first = small.reserve_open().unwrap();
        assert_eq!(
            small.reserve_open().err().unwrap().code(),
            CipherErrorCode::TooManyObjects
        );
        drop(first);
        assert!(small.reserve_open().is_ok());
    }

    // Unit test: a budget failure while retaining emitted output
    // permanently invalidates the Encryptor/Decryptor; subsequent
    // update/finalize fail closed instead of silently producing
    // truncated output from a half-advanced state.
    #[test]
    fn encryptor_decryptor_poisoned_after_budget_failure() {
        let key: [u8; KEY_LEN] = std::array::from_fn(|_| 0x83);
        let iv: [u8; GCM_IV_LEN] = std::array::from_fn(|_| 0x84);
        let limits = CipherLimits {
            max_input: 64,
            max_aad: 64,
        };
        let small = Arc::new(CipherBudget::with_limits(4, 4));
        let mut enc = Encryptor::with_budget(
            CipherAlgorithm::Aes256Gcm,
            &key,
            &iv,
            false,
            limits,
            Arc::clone(&small),
        )
        .unwrap();
        assert!(enc.update(b"hello").is_err());
        assert_eq!(
            enc.update(b"again").unwrap_err().code(),
            CipherErrorCode::State
        );
        assert_eq!(enc.finalize().unwrap_err().code(), CipherErrorCode::State);

        let small = Arc::new(CipherBudget::with_limits(4, 4));
        let mut dec =
            Decryptor::with_budget(CipherAlgorithm::Aes256Gcm, &key, &iv, false, limits, small)
                .unwrap();
        assert!(dec.update(b"hello").is_err());
        assert_eq!(
            dec.update(b"again").unwrap_err().code(),
            CipherErrorCode::State
        );
        assert_eq!(dec.finalize().unwrap_err().code(), CipherErrorCode::State);
    }

    // Unit test: CipherTable handle lifecycle and open-cap enforcement.
    #[test]
    fn cipher_table_manages_handles_and_close_releases_budget() {
        let budget = Arc::new(CipherBudget::with_limits(1, 32));
        let mut table = CipherTable::new(CipherLimits::default(), budget);
        let key = [0x91u8; KEY_LEN];
        let iv = [0x92u8; GCM_IV_LEN];

        let id = table
            .create(
                CipherDirection::Encrypt,
                CipherAlgorithm::Aes256Gcm,
                &key,
                &iv,
                false,
            )
            .unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(
            table
                .create(
                    CipherDirection::Encrypt,
                    CipherAlgorithm::Aes256Gcm,
                    &key,
                    &iv,
                    false
                )
                .unwrap_err()
                .code(),
            CipherErrorCode::TooManyObjects
        );
        let mut ct = table.get_mut(id).unwrap().update(b"abc").unwrap();
        ct.extend(table.get_mut(id).unwrap().finalize().unwrap());
        let tag = table.get(id).unwrap().auth_tag().unwrap();
        table.close(id);
        table.close(id);
        assert!(table.is_empty());
        assert_eq!(table.get(id).err().unwrap().code(), CipherErrorCode::Closed);

        let dec_id = table
            .create(
                CipherDirection::Decrypt,
                CipherAlgorithm::Aes256Gcm,
                &key,
                &iv,
                false,
            )
            .unwrap();
        table.get_mut(dec_id).unwrap().set_tag(&tag).unwrap();
        let mut pt = table.get_mut(dec_id).unwrap().update(&ct).unwrap();
        pt.extend(table.get_mut(dec_id).unwrap().finalize().unwrap());
        assert_eq!(pt, b"abc");
    }

    // Unit test: boundary check for key and IV lengths.
    #[test]
    fn key_and_iv_lengths_are_enforced() {
        let key = [0u8; KEY_LEN];
        let iv = [0u8; GCM_IV_LEN];
        for length in [0usize, 1, 15, 31, 33] {
            assert_eq!(
                CipherState::new(
                    CipherDirection::Encrypt,
                    CipherAlgorithm::Aes256Gcm,
                    &vec![0u8; length],
                    &iv,
                    false,
                    CipherLimits::default(),
                    budget(),
                )
                .err()
                .unwrap()
                .code(),
                CipherErrorCode::Key
            );
        }
        // GCM accepts arbitrary nonce lengths (1..=1024); only empty and
        // oversized nonces are rejected.
        for length in [1usize, 11, 12, 13, 16] {
            let nonce: Vec<u8> = (0..length).map(|_| 0u8).collect();
            assert!(
                CipherState::new(
                    CipherDirection::Encrypt,
                    CipherAlgorithm::Aes256Gcm,
                    &key,
                    &nonce,
                    false,
                    CipherLimits::default(),
                    budget(),
                )
                .is_ok(),
                "GCM nonce length {length} must be accepted"
            );
        }
        for length in [0usize, 1025] {
            assert_eq!(
                CipherState::new(
                    CipherDirection::Encrypt,
                    CipherAlgorithm::Aes256Gcm,
                    &key,
                    &vec![0u8; length],
                    false,
                    CipherLimits::default(),
                    budget(),
                )
                .err()
                .unwrap()
                .code(),
                CipherErrorCode::Iv
            );
        }
        for length in [0usize, 12, 15, 17] {
            assert_eq!(
                CipherState::new(
                    CipherDirection::Encrypt,
                    CipherAlgorithm::Aes256Cbc,
                    &key,
                    &vec![0u8; length],
                    true,
                    CipherLimits::default(),
                    budget(),
                )
                .err()
                .unwrap()
                .code(),
                CipherErrorCode::Iv
            );
        }
    }

    // Unit test: exact error code strings and message invariants.
    #[test]
    fn errors_have_stable_codes_and_safe_messages() {
        for (code, expected) in [
            (CipherErrorCode::Algorithm, "VAEL_CRYPTO_ALGORITHM"),
            (CipherErrorCode::Key, "VAEL_CRYPTO_KEY"),
            (CipherErrorCode::Iv, "VAEL_CRYPTO_IV"),
            (CipherErrorCode::Tag, "VAEL_CRYPTO_TAG"),
            (CipherErrorCode::MissingTag, "VAEL_CRYPTO_TAG"),
            (CipherErrorCode::Authentication, "VAEL_CRYPTO_AUTH"),
            (CipherErrorCode::Padding, "VAEL_CRYPTO_PADDING"),
            (CipherErrorCode::State, "VAEL_CRYPTO_STATE"),
            (CipherErrorCode::Closed, "VAEL_CRYPTO_CLOSED"),
            (CipherErrorCode::Unsupported, "VAEL_CRYPTO_UNSUPPORTED"),
            (CipherErrorCode::Limit, "VAEL_CRYPTO_LIMIT"),
            (
                CipherErrorCode::TooManyObjects,
                "VAEL_CRYPTO_TOO_MANY_OBJECTS",
            ),
            (CipherErrorCode::Busy, "VAEL_CRYPTO_BUSY"),
            (CipherErrorCode::Internal, "VAEL_CRYPTO_INTERNAL"),
        ] {
            let err = CipherError::new(code);
            assert_eq!(err.code().as_str(), expected);
            let message = err.message();
            assert!(!message.is_empty());
            assert!(!message.contains('\u{0}'));
            assert_eq!(err.to_string(), message);
        }
    }

    // Unit test: key length checked before empty/IV/padding checks and redacted Debug.
    #[test]
    fn cbc_validates_key_length_before_empty_and_iv_and_redacts_debug() {
        assert_eq!(
            cbc_decrypt(b"bad", &[0u8; CBC_IV_LEN], false, b"")
                .unwrap_err()
                .code(),
            CipherErrorCode::Key
        );
        assert_eq!(
            cbc_decrypt(b"bad", &[0u8; 3], false, b"")
                .unwrap_err()
                .code(),
            CipherErrorCode::Key
        );
        assert_eq!(
            cbc_encrypt(b"bad", &[0u8; 3], false, b"")
                .unwrap_err()
                .code(),
            CipherErrorCode::Key
        );

        let key = [0xabu8; KEY_LEN];
        let iv = [0xcdu8; GCM_IV_LEN];
        let enc = Encryptor::new(CipherAlgorithm::Aes256Gcm, &key, &iv, false).unwrap();
        let dec = Decryptor::new(CipherAlgorithm::Aes256Gcm, &key, &iv, false).unwrap();
        let enc_dbg = format!("{enc:?}");
        let dec_dbg = format!("{dec:?}");
        assert!(enc_dbg.contains("[REDACTED]"));
        assert!(dec_dbg.contains("[REDACTED]"));
        assert!(!enc_dbg.contains("171"));
        assert!(!dec_dbg.contains("171"));
    }

    #[test]
    fn symmetric_cipher_encrypt_decrypt_matches_nist_vectors() {
        // NIST SP 800-38A CBC vectors (NoPadding single block)
        let cbc_iv = decode_hex("000102030405060708090a0b0c0d0e0f");
        let cbc_pt = decode_hex("6bc1bee22e409f96e93d7e117393172a");
        for (name, key_hex, expected_ct_hex) in [
            (
                "aes-128-cbc",
                "2b7e151628aed2a6abf7158809cf4f3c",
                "7649abac8119b246cee98e9b12e9197d",
            ),
            (
                "aes-192-cbc",
                "8e73b0f7da0e6452c810f32b809079e562f8ead2522c6b7b",
                "4f021db243bc633d7178183a9fa071e8",
            ),
            (
                "aes-256-cbc",
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                "f58c4c04d6e5f1ba779eabfb5f7bfbd6",
            ),
        ] {
            let alg = SymmetricAlgorithm::parse(name).unwrap();
            let key = decode_hex(key_hex);
            let res = cipher_encrypt(alg, &key, &cbc_iv, None, false, &cbc_pt).unwrap();
            assert_eq!(res.ciphertext, decode_hex(expected_ct_hex));
            assert_eq!(res.tag, None);
            let dec =
                cipher_decrypt(alg, &key, &cbc_iv, None, None, false, &res.ciphertext).unwrap();
            assert_eq!(dec, cbc_pt);

            // PKCS#7 round-trip
            let padded =
                cipher_encrypt(alg, &key, &cbc_iv, None, true, b"hello node:crypto").unwrap();
            assert_eq!(
                cipher_decrypt(alg, &key, &cbc_iv, None, None, true, &padded.ciphertext).unwrap(),
                b"hello node:crypto"
            );
        }

        // NIST SP 800-38D GCM vectors (128, 192, 256)
        let gcm_cases = [
            (
                "aes-128-gcm",
                "feffe9928665731c6d6a8f9467308308",
                "cafebabefacedbaddecaf888",
                "feedfacedeadbeeffeedfacedeadbeefabaddad2",
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
                "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091",
                "5bc94fbc3221a5db94fae95ae7121a47",
            ),
            (
                "aes-192-gcm",
                "000000000000000000000000000000000000000000000000",
                "000000000000000000000000",
                "",
                "00000000000000000000000000000000",
                "98e7247c07f0fe411c267e4384b0f600",
                "2ff58d80033927ab8ef4d4587514f0fb",
            ),
            (
                "aes-256-gcm",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "000000000000000000000000",
                "",
                "00000000000000000000000000000000",
                "cea7403d4d606b6e074ec5d3baf39d18",
                "d0d1c8a799996bf0265b98b5d48ab919",
            ),
        ];
        for (name, key_h, iv_h, aad_h, pt_h, ct_h, tag_h) in gcm_cases {
            let alg = SymmetricAlgorithm::parse(name).unwrap();
            let key = decode_hex(key_h);
            let iv = decode_hex(iv_h);
            let aad = decode_hex(aad_h);
            let pt = decode_hex(pt_h);
            let res = cipher_encrypt(alg, &key, &iv, Some(&aad), true, &pt).unwrap();
            assert_eq!(res.ciphertext, decode_hex(ct_h));
            assert_eq!(res.tag.unwrap().to_vec(), decode_hex(tag_h));

            let dec = cipher_decrypt(
                alg,
                &key,
                &iv,
                Some(&aad),
                res.tag.as_ref().map(|t| t.as_slice()),
                true,
                &res.ciphertext,
            )
            .unwrap();
            assert_eq!(dec, pt);

            // Tampered tag must fail with Authentication.
            let mut bad_tag = res.tag.unwrap();
            bad_tag[0] ^= 0xff;
            assert_eq!(
                cipher_decrypt(
                    alg,
                    &key,
                    &iv,
                    Some(&aad),
                    Some(&bad_tag),
                    true,
                    &res.ciphertext
                )
                .unwrap_err()
                .code(),
                CipherErrorCode::Authentication
            );
        }

        // Validation guards
        let wrong_key: [u8; 32] = std::array::from_fn(|_| 0);
        let gcm_iv: [u8; 12] = std::array::from_fn(|_| 0);
        assert_eq!(
            cipher_encrypt(
                SymmetricAlgorithm::Aes128Gcm,
                &wrong_key,
                &gcm_iv,
                None,
                true,
                b"hi"
            )
            .unwrap_err()
            .code(),
            CipherErrorCode::Key
        );
        let cbc_key: [u8; 16] = std::array::from_fn(|_| 0);
        let cbc_iv: [u8; 16] = std::array::from_fn(|_| 0);
        assert_eq!(
            cipher_encrypt(
                SymmetricAlgorithm::Aes128Cbc,
                &cbc_key,
                &cbc_iv,
                Some(b"aad"),
                true,
                b"hi"
            )
            .unwrap_err()
            .code(),
            CipherErrorCode::Unsupported
        );
    }

    #[test]
    fn chacha20_poly1305_matches_node_vector() {
        let key = decode_hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
        let nonce = decode_hex("070000004041424344454647");
        let aad = decode_hex("50515253c0c1c2c3c4c5c6c7");
        let plaintext = b"Ladies and Gentlemen of the class of 99: If I could offer you only one tip for the future, sunscreen would be it.";
        let expected_ct = decode_hex(
            "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d63dbea45e8cb767119893d42fb3fb31870068d64ed10f0b2a1284fca06498743790c8e4302c7cced8851afea52114490ce6be61a2e9d7749342cc8cd84e2acaac2ee3defbc01c6287fc7e9627818b8f563b",
        );
        let expected_tag = decode_hex("ceb63a7517d181b5e37cc221f549c4ef");

        let enc = cipher_encrypt(
            SymmetricAlgorithm::ChaCha20Poly1305,
            &key,
            &nonce,
            Some(&aad),
            false,
            plaintext,
        )
        .unwrap();
        assert_eq!(enc.ciphertext, expected_ct);
        assert_eq!(enc.tag.unwrap().to_vec(), expected_tag);

        // Chunked streaming produces identical bytes with the full tag;
        // truncated ChaCha20-Poly1305 tag lengths are rejected (RFC 8439
        // section 2.8 requires a 16-byte tag).
        assert_eq!(
            CipherState::new_symmetric_with_tag_len(
                CipherDirection::Encrypt,
                SymmetricAlgorithm::ChaCha20Poly1305,
                &key,
                &nonce,
                false,
                CipherLimits::default(),
                budget(),
                12,
            )
            .unwrap_err()
            .code(),
            CipherErrorCode::Tag
        );
        let mut state = CipherState::new_symmetric_with_tag_len(
            CipherDirection::Encrypt,
            SymmetricAlgorithm::ChaCha20Poly1305,
            &key,
            &nonce,
            false,
            CipherLimits::default(),
            budget(),
            16,
        )
        .unwrap();
        state.set_aad(aad.clone()).unwrap();
        let mut streamed = Vec::new();
        for chunk in plaintext.chunks(7) {
            streamed.extend(state.update(chunk).unwrap());
        }
        streamed.extend(state.finalize().unwrap());
        assert_eq!(streamed, expected_ct);
        assert_eq!(state.auth_tag().unwrap().len(), 16);
        assert_eq!(state.auth_tag().unwrap(), expected_tag[..16]);

        let mut dec_state = CipherState::new_symmetric_with_tag_len(
            CipherDirection::Decrypt,
            SymmetricAlgorithm::ChaCha20Poly1305,
            &key,
            &nonce,
            false,
            CipherLimits::default(),
            budget(),
            16,
        )
        .unwrap();
        dec_state.set_aad(aad).unwrap();
        dec_state.set_tag(&expected_tag).unwrap();
        let mut recovered = dec_state.update(&expected_ct).unwrap();
        recovered.extend(dec_state.finalize().unwrap());
        assert_eq!(recovered, plaintext);
    }

    #[test]
    fn aes_ccm_matches_node_vector() {
        let key = decode_hex("404142434445464748494a4b4c4d4e4f");
        let nonce = decode_hex("10111213141516");
        let aad = decode_hex("0001020304050607");
        let plaintext = decode_hex("20212223");
        let mut state = CipherState::new_symmetric_with_tag_len(
            CipherDirection::Encrypt,
            SymmetricAlgorithm::Aes128Ccm,
            &key,
            &nonce,
            false,
            CipherLimits::default(),
            budget(),
            4,
        )
        .unwrap();
        state.set_aad(aad.clone()).unwrap();
        // Node/OpenSSL CCM emits ciphertext from the single update call;
        // finalize returns an empty buffer.
        let ciphertext = state.update(&plaintext).unwrap();
        assert!(state.finalize().unwrap().is_empty());
        assert_eq!(encode_hex(&ciphertext), "7162015b");
        assert_eq!(encode_hex(&state.auth_tag().unwrap()), "4dac255d");

        let mut dec_state = CipherState::new_symmetric_with_tag_len(
            CipherDirection::Decrypt,
            SymmetricAlgorithm::Aes128Ccm,
            &key,
            &nonce,
            false,
            CipherLimits::default(),
            budget(),
            4,
        )
        .unwrap();
        dec_state.set_aad(aad).unwrap();
        dec_state.set_tag(&decode_hex("4dac255d")).unwrap();
        dec_state.update(&ciphertext).unwrap();
        assert_eq!(dec_state.finalize().unwrap(), plaintext);
    }

    #[test]
    fn ccm_limits_and_tag_policy_are_enforced() {
        // 13-byte nonce => L = 2 => at most 65,535 plaintext bytes.
        let key: [u8; 16] = std::array::from_fn(|_| 7);
        let nonce13: [u8; 13] = std::array::from_fn(|_| 3);
        let too_long = vec![0u8; 65_536];
        assert_eq!(
            cipher_encrypt(
                SymmetricAlgorithm::Aes128Ccm,
                &key,
                &nonce13,
                Some(b"aad"),
                false,
                &too_long,
            )
            .unwrap_err()
            .code(),
            CipherErrorCode::Limit
        );
        // Declared plaintextLength beyond the RFC 3610 limit is rejected
        // up front, before any update.
        let mut state = CipherState::new_symmetric(
            CipherDirection::Encrypt,
            SymmetricAlgorithm::Aes128Ccm,
            &key,
            &nonce13,
            false,
            CipherLimits::default(),
            budget(),
        )
        .unwrap();
        assert_eq!(
            state.set_ccm_plaintext_length(65_536).unwrap_err().code(),
            CipherErrorCode::Limit
        );
        state.set_ccm_plaintext_length(65_535).unwrap();
        // A declared length that does not match the single update errors.
        assert_eq!(
            state.update(b"short").unwrap_err().code(),
            CipherErrorCode::State
        );
        // GCM tag lengths outside {4, 8, 12..=16} are rejected.
        for bad_len in [5usize, 6, 7, 9, 10, 11] {
            let gcm_nonce: [u8; 12] = std::array::from_fn(|_| 0);
            assert_eq!(
                CipherState::new_symmetric_with_tag_len(
                    CipherDirection::Encrypt,
                    SymmetricAlgorithm::Aes128Gcm,
                    &key,
                    &gcm_nonce,
                    false,
                    CipherLimits::default(),
                    budget(),
                    bad_len,
                )
                .unwrap_err()
                .code(),
                CipherErrorCode::Tag
            );
        }
        // CCM tag lengths must be even.
        let ccm_nonce: [u8; 11] = std::array::from_fn(|_| 0);
        assert_eq!(
            CipherState::new_symmetric_with_tag_len(
                CipherDirection::Encrypt,
                SymmetricAlgorithm::Aes128Ccm,
                &key,
                &ccm_nonce,
                false,
                CipherLimits::default(),
                budget(),
                5,
            )
            .unwrap_err()
            .code(),
            CipherErrorCode::Tag
        );
    }

    #[test]
    fn set_auto_padding_false_after_update_decrypts_held_back_block() {
        let key: [u8; 32] = std::array::from_fn(|_| 9);
        let iv: [u8; 16] = std::array::from_fn(|_| 4);
        let plaintext = b"0123456789abcdef0123456789abcdef";
        let mut enc = Encryptor::new(CipherAlgorithm::Aes256Cbc, &key, &iv, true).unwrap();
        enc.update(plaintext).unwrap();
        let ciphertext = enc.finalize().unwrap();
        assert_eq!(ciphertext.len(), 48);
        let mut dec = Decryptor::new(CipherAlgorithm::Aes256Cbc, &key, &iv, true).unwrap();
        dec.update(&ciphertext).unwrap();
        dec.set_auto_padding(false).unwrap();
        let recovered = dec.finalize().unwrap();
        assert_eq!(recovered.len(), 48);
        assert_eq!(&recovered[..32], b"0123456789abcdef0123456789abcdef");
        // The held-back final block decrypts to the padding block contents.
        assert_eq!(&recovered[32..], &[16u8; 16]);
    }

    #[test]
    fn gcm_variable_iv_and_truncated_tag_match_node() {
        let key = [0u8; 32];
        let iv16 = decode_hex("000102030405060708090a0b0c0d0e0f");
        let plaintext = b"hello variable iv world";
        let enc = cipher_encrypt(
            SymmetricAlgorithm::Aes256Gcm,
            &key,
            &iv16,
            None,
            false,
            plaintext,
        )
        .unwrap();
        assert_eq!(
            encode_hex(&enc.ciphertext),
            "cd16f0268c8d8308bd93128769eb166487b61b9d5003ac"
        );
        assert_eq!(
            encode_hex(&enc.tag.unwrap()),
            "0fb6616261ed607fe238d7c14a13820b"
        );
        let recovered = cipher_decrypt(
            SymmetricAlgorithm::Aes256Gcm,
            &key,
            &iv16,
            None,
            Some(&decode_hex("0fb6616261ed607fe238d7c14a13820b")),
            false,
            &enc.ciphertext,
        )
        .unwrap();
        assert_eq!(recovered, plaintext);

        // Truncated (12-byte) tag, as produced by Node with authTagLength: 12.
        let iv12 = decode_hex("000102030405060708090a0b");
        let mut state = CipherState::new_symmetric_with_tag_len(
            CipherDirection::Encrypt,
            SymmetricAlgorithm::Aes256Gcm,
            &key,
            &iv12,
            false,
            CipherLimits::default(),
            budget(),
            12,
        )
        .unwrap();
        let mut ct = state.update(b"hello truncated tag world").unwrap();
        ct.extend(state.finalize().unwrap());
        assert_eq!(
            encode_hex(&ct),
            "e0ae5f3e6fddfb8bb71631848966ba2c200dcfbac8f2fd9aab"
        );
        assert_eq!(
            encode_hex(&state.auth_tag().unwrap()),
            "29608a86ef275bf9c2472997"
        );
    }

    #[test]
    fn ctr_cfb_ofb_ecb_match_node_vectors() {
        let cases: [(SymmetricAlgorithm, &str, &str, &str, &str); 4] = [
            (
                SymmetricAlgorithm::Aes128Ctr,
                "2b7e151628aed2a6abf7158809cf4f3c",
                "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
                "hello ctr world hello ctr",
                "84e9b31ff7401fc480f2611a98f2c5c45e4e1050085332176a",
            ),
            (
                SymmetricAlgorithm::Aes256Cfb,
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                "000102030405060708090a0b0c0d0e0f",
                "hello cfb world hello cfb",
                "dfda56319b19eabbf5d08df899a24b6a4303330241202c3b48",
            ),
            (
                SymmetricAlgorithm::Aes128Ofb,
                "2b7e151628aed2a6abf7158809cf4f3c",
                "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
                "hello ofb world hello ofb",
                "84e9b31ff74013d690f2611a98f2c5c4f11d7c77c087f19457",
            ),
            (
                SymmetricAlgorithm::Aes256Ecb,
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                "",
                "hello ecb world!",
                "18f1bdc4757b7411553d313a311664754c45dfb3b3b484ec35b0512dc8c1c4d6",
            ),
        ];
        for (alg, key_hex, iv_hex, plaintext, expected_hex) in cases {
            let key = decode_hex(key_hex);
            let iv = decode_hex(iv_hex);
            // ECB input must be a whole number of blocks (16 bytes here).
            let enc = cipher_encrypt(alg, &key, &iv, None, true, plaintext.as_bytes()).unwrap();
            assert_eq!(encode_hex(&enc.ciphertext), expected_hex, "{alg:?}");
            let recovered =
                cipher_decrypt(alg, &key, &iv, None, None, true, &enc.ciphertext).unwrap();
            assert_eq!(recovered, plaintext.as_bytes(), "{alg:?}");
        }
    }

    #[test]
    fn cbc_update_emits_block_aligned_output_immediately() {
        let key: [u8; 32] = std::array::from_fn(|_| 0x42);
        let iv: [u8; 16] = std::array::from_fn(|_| 0x11);
        let mut enc = state(
            CipherDirection::Encrypt,
            CipherAlgorithm::Aes256Cbc,
            &key,
            &iv,
            true,
        );
        let first = enc.update(&[7u8; 32]).unwrap();
        assert_eq!(first.len(), 32, "two full blocks emit immediately");
        let second = enc.update(&[9u8; 4]).unwrap();
        assert!(second.is_empty(), "partial block is held");
        let tail = enc.finalize().unwrap();
        assert_eq!(tail.len(), 16, "finalize emits the padded last block");
    }
}
