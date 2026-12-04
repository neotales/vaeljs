//! SIMD BLAKE3 hashing/KDF/MAC and pure-Rust BLAKE2b/BLAKE2s variable-length
//! hashing and keyed MACs.
//!
//! # Algorithms
//!
//! * **BLAKE3** (`blake3_hash`, `blake3_keyed`, `blake3_derive_key`, and
//!   [`Blake3Hasher`]): supports arbitrary extendable-output (XOF) lengths from
//!   `1` to [`MAX_BLAKE3_OUTPUT_BYTES`] (64 KiB) with runtime SIMD dispatch.
//! * **BLAKE2b** (`blake2b`): variable output length (`1..=64`) and optional
//!   key (`0..=64`).
//! * **BLAKE2s** (`blake2s`): variable output length (`1..=32`) and optional
//!   key (`0..=32`).

use std::fmt;

use blake2::digest::Output;
use blake2::digest::block_api::{BufferKindUser, VariableOutputCore};
use blake2::digest::block_buffer::{Lazy, LazyBuffer};
use blake2::digest::typenum::Unsigned;
use blake2::{Blake2bVarCore, Blake2sVarCore};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

/// Default BLAKE3 output length in bytes (256-bit digest).
pub const DEFAULT_BLAKE3_OUTPUT_BYTES: usize = 32;

/// Maximum BLAKE3 XOF output length accepted in bytes (64 KiB).
pub const MAX_BLAKE3_OUTPUT_BYTES: usize = 65_536;

/// Required key length in bytes for keyed BLAKE3.
pub const BLAKE3_KEY_LEN: usize = 32;

/// Maximum BLAKE2b output length in bytes (512 bits).
pub const BLAKE2B_MAX_OUTPUT: usize = 64;

/// Maximum BLAKE2b key length in bytes.
pub const BLAKE2B_MAX_KEY: usize = 64;

/// Maximum BLAKE2s output length in bytes (256 bits).
pub const BLAKE2S_MAX_OUTPUT: usize = 32;

/// Maximum BLAKE2s key length in bytes.
pub const BLAKE2S_MAX_KEY: usize = 32;

/// Stable machine-readable failure category for [`BlakeError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum BlakeErrorCode {
    /// The key length is invalid for the chosen algorithm.
    Key,
    /// The output length is outside the valid range.
    Range,
    /// An output allocation exceeded a documented bound or failed.
    Limit,
}

impl BlakeErrorCode {
    /// Stable `VAEL_CRYPTO_*` code string, or `None` for range errors.
    #[must_use]
    pub const fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::Key => "VAEL_CRYPTO_KEY",
            Self::Limit => "VAEL_CRYPTO_LIMIT",
            Self::Range => return None,
        })
    }

    /// Fixed human-readable message for this failure category.
    #[must_use]
    pub const fn default_message(self) -> &'static str {
        match self {
            Self::Key => "invalid key length for BLAKE operation",
            Self::Range => "output length is outside its documented range",
            Self::Limit => "output allocation exceeds the crypto size limit",
        }
    }
}

impl fmt::Display for BlakeErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str().unwrap_or("RANGE_ERROR"))
    }
}

/// Failure returned by BLAKE2 and BLAKE3 operations.
///
/// Messages are fixed per [`BlakeErrorCode`] and never echo inputs or keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("{}", .code.default_message())]
#[non_exhaustive]
pub struct BlakeError {
    code: BlakeErrorCode,
}

impl BlakeError {
    /// Create an error for `code`.
    #[must_use]
    pub const fn new(code: BlakeErrorCode) -> Self {
        Self { code }
    }

    /// The stable failure category.
    #[must_use]
    pub const fn code(self) -> BlakeErrorCode {
        self.code
    }

    /// Fixed message safe to expose to callers.
    #[must_use]
    pub const fn message(self) -> &'static str {
        self.code.default_message()
    }
}

/// Alias for [`BlakeError`] exposed for BLAKE2/BLAKE3 callers.
pub type CryptoError = BlakeError;

/// Alias for [`BlakeErrorCode`] exposed for BLAKE2/BLAKE3 callers.
pub type CryptoErrorCode = BlakeErrorCode;

fn alloc_output(len: usize) -> Result<Vec<u8>, BlakeError> {
    let mut out = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|_| BlakeError::new(BlakeErrorCode::Limit))?;
    out.resize(len, 0);
    Ok(out)
}

fn finalize_blake3_xof(hasher: &blake3::Hasher, output_len: usize) -> Result<Vec<u8>, BlakeError> {
    if output_len == 0 || output_len > MAX_BLAKE3_OUTPUT_BYTES {
        return Err(BlakeError::new(BlakeErrorCode::Range));
    }
    let mut out = alloc_output(output_len)?;
    let mut xof = hasher.finalize_xof();
    xof.fill(&mut out);
    xof.zeroize();
    Ok(out)
}

/// Streaming BLAKE3 hasher supporting standard hashing, keyed MAC, and key derivation.
///
/// Internal state is zeroized on drop.
///
/// # Example
///
/// ```
/// use vaeljs_std::crypto::blake::{Blake3Hasher, DEFAULT_BLAKE3_OUTPUT_BYTES};
///
/// let mut hasher = Blake3Hasher::new();
/// hasher.update(b"hello ");
/// hasher.update(b"world");
/// let digest = hasher.finalize_xof(DEFAULT_BLAKE3_OUTPUT_BYTES)?;
/// assert_eq!(digest.len(), 32);
/// # Ok::<(), vaeljs_std::crypto::blake::CryptoError>(())
/// ```
#[derive(Clone)]
pub struct Blake3Hasher {
    inner: blake3::Hasher,
}

impl Blake3Hasher {
    /// Create a new standard BLAKE3 hasher.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: blake3::Hasher::new(),
        }
    }

    /// Create a new keyed BLAKE3 hasher from a 32-byte key.
    ///
    /// Copies the key into a [`Zeroizing`] array before constructing the hasher.
    pub fn new_keyed(key: &[u8]) -> Result<Self, CryptoError> {
        if key.len() != BLAKE3_KEY_LEN {
            return Err(BlakeError::new(BlakeErrorCode::Key));
        }
        let mut key_buf = Zeroizing::new([0u8; BLAKE3_KEY_LEN]);
        key_buf.copy_from_slice(key);
        Ok(Self {
            inner: blake3::Hasher::new_keyed(&key_buf),
        })
    }

    /// Create a new BLAKE3 key-derivation hasher for `context`.
    #[must_use]
    pub fn new_derive_key(context: &str) -> Self {
        Self {
            inner: blake3::Hasher::new_derive_key(context),
        }
    }

    /// Feed `data` into the hasher.
    pub fn update(&mut self, data: &[u8]) -> &mut Self {
        self.inner.update(data);
        self
    }

    /// Finalize the current state and extract `output_len` XOF bytes.
    ///
    /// Returns [`BlakeErrorCode::Range`] if `output_len` is `0` or exceeds
    /// [`MAX_BLAKE3_OUTPUT_BYTES`].
    pub fn finalize_xof(&self, output_len: usize) -> Result<Vec<u8>, CryptoError> {
        finalize_blake3_xof(&self.inner, output_len)
    }
}

impl Default for Blake3Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Blake3Hasher {
    fn drop(&mut self) {
        self.inner.zeroize();
    }
}

impl fmt::Debug for Blake3Hasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Blake3Hasher").finish_non_exhaustive()
    }
}

/// Compute an unkeyed BLAKE3 XOF digest of `data` with `output_len` bytes.
///
/// Validates `1..=MAX_BLAKE3_OUTPUT_BYTES`.
///
/// # Example
///
/// ```
/// use vaeljs_std::crypto::blake::{DEFAULT_BLAKE3_OUTPUT_BYTES, blake3_hash};
///
/// let out = blake3_hash(b"", DEFAULT_BLAKE3_OUTPUT_BYTES)?;
/// assert_eq!(out.len(), 32);
/// # Ok::<(), vaeljs_std::crypto::blake::CryptoError>(())
/// ```
pub fn blake3_hash(data: &[u8], output_len: usize) -> Result<Vec<u8>, CryptoError> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(data);
    let out = finalize_blake3_xof(&hasher, output_len);
    hasher.zeroize();
    out
}

/// Compute a keyed BLAKE3 MAC/PRF over `data` using a 32-byte `key` and
/// `output_len` XOF bytes.
///
/// Validates `key.len() == 32` and `1..=MAX_BLAKE3_OUTPUT_BYTES`. Copies the
/// key into a [`Zeroizing`] buffer before hashing.
pub fn blake3_keyed(key: &[u8], data: &[u8], output_len: usize) -> Result<Vec<u8>, CryptoError> {
    let mut hasher = Blake3Hasher::new_keyed(key)?;
    hasher.update(data);
    hasher.finalize_xof(output_len)
}

/// Derive `output_len` bytes from `key_material` using BLAKE3 key derivation
/// with domain-separation `context`.
///
/// Validates `1..=MAX_BLAKE3_OUTPUT_BYTES`.
pub fn blake3_derive_key(
    context: &str,
    key_material: &[u8],
    output_len: usize,
) -> Result<Vec<u8>, CryptoError> {
    let mut hasher = Blake3Hasher::new_derive_key(context);
    hasher.update(key_material);
    hasher.finalize_xof(output_len)
}

fn run_blake2<C>(
    data: &[u8],
    key: Option<&[u8]>,
    output_len: usize,
    max_key: usize,
    max_out: usize,
    make_core: fn(usize, usize) -> C,
) -> Result<Vec<u8>, CryptoError>
where
    C: VariableOutputCore + BufferKindUser<BufferKind = Lazy>,
{
    if output_len == 0 || output_len > max_out {
        return Err(BlakeError::new(BlakeErrorCode::Range));
    }

    // RFC 7693 Section 2.5: an empty key slice (kk = 0) is unkeyed.
    let key = key.filter(|k| !k.is_empty());
    if let Some(k) = key
        && k.len() > max_key
    {
        return Err(BlakeError::new(BlakeErrorCode::Key));
    }

    let mut out = alloc_output(output_len)?;
    let key_len = key.map_or(0, <[u8]>::len);
    let mut core = make_core(key_len, output_len);

    let block_len = C::BlockSize::USIZE;
    let mut padded_key = Zeroizing::new([0u8; BLAKE2B_MAX_KEY * 2]);
    let mut buffer = if let Some(k) = key {
        padded_key[..k.len()].copy_from_slice(k);
        LazyBuffer::new(&padded_key[..block_len])
    } else {
        LazyBuffer::default()
    };

    buffer.digest_blocks(data, |blocks| core.update_blocks(blocks));

    let mut full_res = Output::<C>::default();
    core.finalize_variable_core(&mut buffer, &mut full_res);
    out.copy_from_slice(&full_res[..output_len]);

    buffer.zeroize();
    full_res.as_mut_slice().zeroize();

    Ok(out)
}

/// Compute a BLAKE2b digest or keyed MAC of `data` with `output_len` bytes.
///
/// Validates `1..=BLAKE2B_MAX_OUTPUT` (`64`) for `output_len` and `0..=BLAKE2B_MAX_KEY`
/// (`64`) for `key`. Passing `Some(&[])` behaves identically to `None` per
/// RFC 7693 Section 2.5.
///
/// # Example
///
/// ```
/// use vaeljs_std::crypto::blake::blake2b;
///
/// let digest = blake2b(b"abc", None, 64)?;
/// assert_eq!(digest.len(), 64);
/// # Ok::<(), vaeljs_std::crypto::blake::CryptoError>(())
/// ```
pub fn blake2b(data: &[u8], key: Option<&[u8]>, output_len: usize) -> Result<Vec<u8>, CryptoError> {
    run_blake2::<Blake2bVarCore>(
        data,
        key,
        output_len,
        BLAKE2B_MAX_KEY,
        BLAKE2B_MAX_OUTPUT,
        |key_len, out_len| Blake2bVarCore::new_with_params(&[], &[], key_len, out_len),
    )
}

/// Compute a BLAKE2s digest or keyed MAC of `data` with `output_len` bytes.
///
/// Validates `1..=BLAKE2S_MAX_OUTPUT` (`32`) for `output_len` and `0..=BLAKE2S_MAX_KEY`
/// (`32`) for `key`. Passing `Some(&[])` behaves identically to `None` per
/// RFC 7693 Section 2.5.
///
/// # Example
///
/// ```
/// use vaeljs_std::crypto::blake::blake2s;
///
/// let digest = blake2s(b"abc", None, 32)?;
/// assert_eq!(digest.len(), 32);
/// # Ok::<(), vaeljs_std::crypto::blake::CryptoError>(())
/// ```
pub fn blake2s(data: &[u8], key: Option<&[u8]>, output_len: usize) -> Result<Vec<u8>, CryptoError> {
    run_blake2::<Blake2sVarCore>(
        data,
        key,
        output_len,
        BLAKE2S_MAX_KEY,
        BLAKE2S_MAX_OUTPUT,
        |key_len, out_len| Blake2sVarCore::new_with_params(&[], &[], key_len, out_len),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLAKE3_TEST_KEY: &[u8] = b"whats the Elvish word for friend";
    const BLAKE3_TEST_CONTEXT: &str = "BLAKE3 2019-12-27 16:29:52 test vectors context";

    fn to_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn pattern_input(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn blake3_official_test_vectors_hash_keyed_derive_key_and_xof() {
        // Official BLAKE3 test vectors (pattern `i % 251`, 131-byte XOF outputs).
        let cases: &[(usize, &str, &str, &str)] = &[
            (
                0,
                "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262e00f03e7b69af26b7faaf09fcd333050338ddfe085b8cc869ca98b206c08243a26f5487789e8f660afe6c99ef9e0c52b92e7393024a80459cf91f476f9ffdbda7001c22e159b402631f277ca96f2defdf1078282314e763699a31c5363165421cce14d",
                "92b2b75604ed3c761f9d6f62392c8a9227ad0ea3f09573e783f1498a4ed60d26b18171a2f22a4b94822c701f107153dba24918c4bae4d2945c20ece13387627d3b73cbf97b797d5e59948c7ef788f54372df45e45e4293c7dc18c1d41144a9758be58960856be1eabbe22c2653190de560ca3b2ac4aa692a9210694254c371e851bc8f",
                "2cc39783c223154fea8dfb7c1b1660f2ac2dcbd1c1de8277b0b0dd39b7e50d7d905630c8be290dfcf3e6842f13bddd573c098c3f17361f1f206b8cad9d088aa4a3f746752c6b0ce6a83b0da81d59649257cdf8eb3e9f7d4998e41021fac119deefb896224ac99f860011f73609e6e0e4540f93b273e56547dfd3aa1a035ba6689d89a0",
            ),
            (
                1,
                "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213c3a6cb8bf623e20cdb535f8d1a5ffb86342d9c0b64aca3bce1d31f60adfa137b358ad4d79f97b47c3d5e79f179df87a3b9776ef8325f8329886ba42f07fb138bb502f4081cbcec3195c5871e6c23e2cc97d3c69a613eba131e5f1351f3f1da786545e5",
                "6d7878dfff2f485635d39013278ae14f1454b8c0a3a2d34bc1ab38228a80c95b6568c0490609413006fbd428eb3fd14e7756d90f73a4725fad147f7bf70fd61c4e0cf7074885e92b0e3f125978b4154986d4fb202a3f331a3fb6cf349a3a70e49990f98fe4289761c8602c4e6ab1138d31d3b62218078b2f3ba9a88e1d08d0dd4cea11",
                "b3e2e340a117a499c6cf2398a19ee0d29cca2bb7404c73063382693bf66cb06c5827b91bf889b6b97c5477f535361caefca0b5d8c4746441c57617111933158950670f9aa8a05d791daae10ac683cbef8faf897c84e6114a59d2173c3f417023a35d6983f2c7dfa57e7fc559ad751dbfb9ffab39c2ef8c4aafebc9ae973a64f0c76551",
            ),
            (
                64,
                "4eed7141ea4a5cd4b788606bd23f46e212af9cacebacdc7d1f4c6dc7f2511b98fc9cc56cb831ffe33ea8e7e1d1df09b26efd2767670066aa82d023b1dfe8ab1b2b7fbb5b97592d46ffe3e05a6a9b592e2949c74160e4674301bc3f97e04903f8c6cf95b863174c33228924cdef7ae47559b10b294acd660666c4538833582b43f82d74",
                "ba8ced36f327700d213f120b1a207a3b8c04330528586f414d09f2f7d9ccb7e68244c26010afc3f762615bbac552a1ca909e67c83e2fd5478cf46b9e811efccc93f77a21b17a152ebaca1695733fdb086e23cd0eb48c41c034d52523fc21236e5d8c9255306e48d52ba40b4dac24256460d56573d1312319afcf3ed39d72d0bfc69acb",
                "a5c4a7053fa86b64746d4bb688d06ad1f02a18fce9afd3e818fefaa7126bf73e9b9493a9befebe0bf0c9509fb3105cfa0e262cde141aa8e3f2c2f77890bb64a4cca96922a21ead111f6338ad5244f2c15c44cb595443ac2ac294231e31be4a4307d0a91e874d36fc9852aeb1265c09b6e0cda7c37ef686fbbcab97e8ff66718be048bb",
            ),
            (
                1024,
                "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af71cf8107265ecdaf8505b95d8fcec83a98a6a96ea5109d2c179c47a387ffbb404756f6eeae7883b446b70ebb144527c2075ab8ab204c0086bb22b7c93d465efc57f8d917f0b385c6df265e77003b85102967486ed57db5c5ca170ba441427ed9afa684e",
                "75c46f6f3d9eb4f55ecaaee480db732e6c2105546f1e675003687c31719c7ba4a78bc838c72852d4f49c864acb7adafe2478e824afe51c8919d06168414c265f298a8094b1ad813a9b8614acabac321f24ce61c5a5346eb519520d38ecc43e89b5000236df0597243e4d2493fd626730e2ba17ac4d8824d09d1a4a8f57b8227778e2de",
                "7356cd7720d5b66b6d0697eb3177d9f8d73a4a5c5e968896eb6a6896843027066c23b601d3ddfb391e90d5c8eccdef4ae2a264bce9e612ba15e2bc9d654af1481b2e75dbabe615974f1070bba84d56853265a34330b4766f8e75edd1f4a1650476c10802f22b64bd3919d246ba20a17558bc51c199efdec67e80a227251808d8ce5bad",
            ),
            (
                1025,
                "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444f4c4a22b4b399155358a994e52bf255de60035742ec71bd08ac275a1b51cc6bfe332b0ef84b409108cda080e6269ed4b3e2c3f7d722aa4cdc98d16deb554e5627be8f955c98e1d5f9565a9194cad0c4285f93700062d9595adb992ae68ff12800ab67a",
                "357dc55de0c7e382c900fd6e320acc04146be01db6a8ce7210b7189bd664ea69362396b77fdc0d2634a552970843722066c3c15902ae5097e00ff53f1e116f1cd5352720113a837ab2452cafbde4d54085d9cf5d21ca613071551b25d52e69d6c81123872b6f19cd3bc1333edf0c52b94de23ba772cf82636cff4542540a7738d5b930",
                "effaa245f065fbf82ac186839a249707c3bddf6d3fdda22d1b95a3c970379bcb5d31013a167509e9066273ab6e2123bc835b408b067d88f96addb550d96b6852dad38e320b9d940f86db74d398c770f462118b35d2724efa13da97194491d96dd37c3c09cbef665953f2ee85ec83d88b88d11547a6f911c8217cca46defa2751e7f3ad",
            ),
            (
                65536,
                "68d647e619a930e7b1082f74f334b0c65a315725569bdc123f0ee11881717bfe8fac26c37377907a14c02ebeb2c99745c2e6c5602092e0efa50e31245104cad4290d110b7456dcb3cdccd0ae2f62e1c041264cbe2e6275a62881964a2d223ad57513a27e47745e64dd1a0f7e2510eaab2138cc875889ffd67979dfa6e2b8137edeee9c",
                "160fb7538a11d83b9b311825a6baef08484d6aabb8276900a1fb08648085cca232af91f00a4719fcfee45e6a2105956b4d04cba1f6373e27cb6929b7aab967a04810dad78d9685e4f12ecc4a5e4a911722951faea1bbac42e9680daf7f0f5519ce209e91aee3e51e97d00a72bdb0a90e609ac28fe2766a940e66a720f922cb9e6861fd",
                "18a76cadb7e87ef4ed8faa11a9f79a0561dfc2b49e00d2c654405f479bcf34c8ecd8c9538ee32a25d6c243846a9d9beff6115b3ab3386022902ededac014461ce5cdcc5fc816daa8498e726b26ada54268879905fbd28d01ae09a62f738daffa49a72ab25fb495a15ff62652dee6195a222e5de2568c77275560ab066914e0820f9ef1",
            ),
        ];

        for &(len, exp_hash, exp_keyed, exp_derive) in cases {
            let input = pattern_input(len);

            // Standard hash: default 32-byte prefix + full 131-byte XOF
            let h32 = blake3_hash(&input, DEFAULT_BLAKE3_OUTPUT_BYTES).unwrap();
            let h131 = blake3_hash(&input, 131).unwrap();
            assert_eq!(to_hex(&h32), &exp_hash[..64]);
            assert_eq!(to_hex(&h131), exp_hash);

            // Keyed hash: default 32-byte prefix + full 131-byte XOF
            let k32 = blake3_keyed(BLAKE3_TEST_KEY, &input, DEFAULT_BLAKE3_OUTPUT_BYTES).unwrap();
            let k131 = blake3_keyed(BLAKE3_TEST_KEY, &input, 131).unwrap();
            assert_eq!(to_hex(&k32), &exp_keyed[..64]);
            assert_eq!(to_hex(&k131), exp_keyed);

            // Key derivation: default 32-byte prefix + full 131-byte XOF
            let d32 = blake3_derive_key(BLAKE3_TEST_CONTEXT, &input, DEFAULT_BLAKE3_OUTPUT_BYTES)
                .unwrap();
            let d131 = blake3_derive_key(BLAKE3_TEST_CONTEXT, &input, 131).unwrap();
            assert_eq!(to_hex(&d32), &exp_derive[..64]);
            assert_eq!(to_hex(&d131), exp_derive);

            // Streaming Blake3Hasher matches single-shot for split chunks
            let mid = len / 2;
            let mut sh = Blake3Hasher::new();
            sh.update(&input[..mid]).update(&input[mid..]);
            assert_eq!(sh.finalize_xof(131).unwrap(), h131);

            let mut sk = Blake3Hasher::new_keyed(BLAKE3_TEST_KEY).unwrap();
            sk.update(&input[..mid]).update(&input[mid..]);
            assert_eq!(sk.finalize_xof(131).unwrap(), k131);

            let mut sd = Blake3Hasher::new_derive_key(BLAKE3_TEST_CONTEXT);
            sd.update(&input[..mid]).update(&input[mid..]);
            assert_eq!(sd.finalize_xof(131).unwrap(), d131);
        }
    }

    #[test]
    fn blake3_max_output_length_succeeds() {
        let out = blake3_hash(b"abc", MAX_BLAKE3_OUTPUT_BYTES).unwrap();
        assert_eq!(out.len(), MAX_BLAKE3_OUTPUT_BYTES);
        assert_eq!(
            &out[..32],
            blake3_hash(b"abc", DEFAULT_BLAKE3_OUTPUT_BYTES)
                .unwrap()
                .as_slice()
        );
    }

    #[test]
    fn blake2b_rfc7693_and_keyed_kats() {
        // RFC 7693 Appendix A & standard unkeyed variable-length KATs
        assert_eq!(
            to_hex(&blake2b(b"abc", None, 64).unwrap()),
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923"
        );
        assert_eq!(
            to_hex(&blake2b(b"", None, 64).unwrap()),
            "786a02f742015903c6c6fd852552d272912f4740e15847618a86e217f71f5419d25e1031afee585313896444934eb04b903a685b1448b755d56f701afe9be2ce"
        );
        assert_eq!(
            to_hex(&blake2b(b"", None, 32).unwrap()),
            "0e5751c026e543b2e8ab2eb06099daa1d1e5df47778f7787faab45cdf12fe3a8"
        );
        assert_eq!(
            to_hex(&blake2b(b"abc", None, 32).unwrap()),
            "bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319"
        );

        // RFC 7693 Section 2.5: empty key slice behaves identically to None (kk = 0)
        assert_eq!(
            blake2b(b"abc", Some(&[]), 64).unwrap(),
            blake2b(b"abc", None, 64).unwrap()
        );
        assert_eq!(
            blake2b(b"", Some(&[]), 32).unwrap(),
            blake2b(b"", None, 32).unwrap()
        );

        // Keyed BLAKE2b KATs (verified against Python hashlib.blake2b)
        let max_key: Vec<u8> = (0..64).collect();
        assert_eq!(
            to_hex(&blake2b(b"abc", Some(&max_key), 64).unwrap()),
            "06bbc3dedf13a31139498655251b7588ccd3bb5aaa071b2d44d8e0a04095579ed590fbfdcf941f4370ce5ce623624e7a76d33e7a8109dcda9b57d72f8f8efa51"
        );
        assert_eq!(
            to_hex(&blake2b(b"hello blake2b", Some(b"secret-key"), 32).unwrap()),
            "8eda83f2d50d176e33cecba8ef8f6122e3ef632665eba00f888336f406c0f0e2"
        );
    }

    #[test]
    fn blake2s_rfc7693_and_keyed_kats() {
        // RFC 7693 Appendix B & standard unkeyed variable-length KATs
        assert_eq!(
            to_hex(&blake2s(b"abc", None, 32).unwrap()),
            "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982"
        );
        assert_eq!(
            to_hex(&blake2s(b"", None, 32).unwrap()),
            "69217a3079908094e11121d042354a7c1f55b6482ca1a51e1b250dfd1ed0eef9"
        );
        assert_eq!(
            to_hex(&blake2s(b"", None, 16).unwrap()),
            "64550d6ffe2c0a01a14aba1eade0200c"
        );

        // RFC 7693 Section 2.5: empty key slice behaves identically to None (kk = 0)
        assert_eq!(
            blake2s(b"", Some(&[]), 32).unwrap(),
            blake2s(b"", None, 32).unwrap()
        );
        assert_eq!(
            blake2s(b"abc", Some(&[]), 32).unwrap(),
            blake2s(b"abc", None, 32).unwrap()
        );

        // Keyed BLAKE2s KATs (verified against Python hashlib.blake2s)
        let max_key: Vec<u8> = (0..32).collect();
        assert_eq!(
            to_hex(&blake2s(b"abc", Some(&max_key), 32).unwrap()),
            "a281f725754969a702f6fe36fc591b7def866e4b70173ece402fc01c064d6b65"
        );
        assert_eq!(
            to_hex(&blake2s(b"hello blake2s", Some(b"secret-key"), 20).unwrap()),
            "cea6908e122bf1f2f42e9e1facd9dbc9d65bb0df"
        );
    }

    #[test]
    fn blake_boundary_and_error_cases() {
        // Invalid output lengths
        for bad_len in [0usize, MAX_BLAKE3_OUTPUT_BYTES + 1] {
            assert_eq!(
                blake3_hash(b"a", bad_len).unwrap_err().code(),
                BlakeErrorCode::Range
            );
            assert_eq!(
                blake3_keyed(&[0u8; 32], b"a", bad_len).unwrap_err().code(),
                BlakeErrorCode::Range
            );
            assert_eq!(
                blake3_derive_key("ctx", b"a", bad_len).unwrap_err().code(),
                BlakeErrorCode::Range
            );
            assert_eq!(
                Blake3Hasher::new()
                    .update(b"a")
                    .finalize_xof(bad_len)
                    .unwrap_err()
                    .code(),
                BlakeErrorCode::Range
            );
        }

        for bad_len in [0usize, BLAKE2B_MAX_OUTPUT + 1] {
            assert_eq!(
                blake2b(b"a", None, bad_len).unwrap_err().code(),
                BlakeErrorCode::Range
            );
        }
        for bad_len in [0usize, BLAKE2S_MAX_OUTPUT + 1] {
            assert_eq!(
                blake2s(b"a", None, bad_len).unwrap_err().code(),
                BlakeErrorCode::Range
            );
        }

        // Invalid key lengths
        for bad_key in [vec![0u8; 0], vec![0u8; 31], vec![0u8; 33]] {
            let err = blake3_keyed(&bad_key, b"a", 32).unwrap_err();
            assert_eq!(err.code(), BlakeErrorCode::Key);
            assert_eq!(err.code().as_str(), Some("VAEL_CRYPTO_KEY"));
            assert_eq!(
                Blake3Hasher::new_keyed(&bad_key).unwrap_err().code(),
                BlakeErrorCode::Key
            );
        }

        assert_eq!(
            blake2b(b"a", Some(&[0u8; 65]), 32).unwrap_err().code(),
            BlakeErrorCode::Key
        );
        assert_eq!(
            blake2s(b"a", Some(&[0u8; 33]), 32).unwrap_err().code(),
            BlakeErrorCode::Key
        );

        // Minimum valid output length = 1 works across all functions
        assert_eq!(blake3_hash(b"a", 1).unwrap().len(), 1);
        assert_eq!(blake2b(b"a", None, 1).unwrap().len(), 1);
        assert_eq!(blake2s(b"a", None, 1).unwrap().len(), 1);
    }

    #[test]
    fn blake3_hasher_debug_redacts_internal_state() {
        let hasher = Blake3Hasher::new_keyed(&[0xaa; 32]).unwrap();
        let dbg_str = format!("{hasher:?}");
        assert!(dbg_str.contains("Blake3Hasher"));
        assert!(!dbg_str.contains("aa"));
    }
}
