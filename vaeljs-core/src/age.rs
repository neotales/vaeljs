//! Synchronous binary age v1 encryption, decryption, and header inspection for `vael:age`.
//!
//! The age format, the post-quantum hybrid ML-KEM-768 + X25519 and X25519
//! recipient/identity handling, header inspection, and the streaming payload
//! are implemented by the Rust [`neotales_age`] crate, a direct implementation
//! of age v1 (the same format as `age` and `rage`). This module defines the
//! JavaScript-facing API, the supported key-type policy (`mlkem768x25519` and
//! `X25519`), the size bounds, the binary-only policy, and the error/code
//! mapping. It is not a sandbox and it does not manage keys for the caller.
//!
//! # Backend decision
//!
//! The backend is `neotales-age` rather than the upstream `age` crate because
//! its entropy failure is a returned [`neotales_age::AgeError::Random`], not a
//! panic, and it exposes explicit read limits
//! ([`neotales_age::AgeReadOptions`]). The upstream crate has no public RNG
//! injection point and panics if the operating system CSPRNG fails, which is a
//! process abort under `panic = "abort"`. `neotales-age` is MIT licensed; its
//! notice ships in `vaeljs-core/THIRD_PARTY_NOTICES.md`.
//!
//! # Interoperability
//!
//! [`encrypt`] returns a standard binary age v1 file encrypted to one
//! ML-KEM-768 + X25519 (`age1pq1...`) or X25519 (`age1...`) recipient.
//! [`decrypt`] accepts standard binary age v1 files encrypted to
//! ML-KEM-768 + X25519 or X25519 recipients. [`inspect`] parses the header of
//! a binary age v1 file without decrypting its payload and reports its stanza
//! types and post-quantum status. ASCII armor, passphrase (scrypt) encryption,
//! SSH keys, plugins, and tagged HPKE recipients (`p256tag*`,
//! `mlkem768p256tag*`) are **not** exposed, even though the backend can parse
//! or produce some of them. A key that is valid age but neither
//! `mlkem768x25519` nor `X25519`, and that fits the key-text bound, is
//! reported as [`AgeErrorCode::Unsupported`], never silently re-interpreted.
//! Key text above the bound is refused as an identity or recipient error before
//! its kind is inspected. An armored file is reported as malformed. A standard
//! `age` 1.3.2 command-line tool can decrypt output from this module, and this
//! module decrypts its binary X25519 and hybrid PQ output; the tests include
//! fixtures produced by that tool and the C2SP/CCTV corpus.
//!
//! # Keys and memory
//!
//! [`generate_identity`] asks the backend for a new post-quantum
//! ML-KEM-768 + X25519 identity by default (`AGE-SECRET-KEY-PQ-1...` /
//! `age1pq1...`), or a legacy X25519 identity (`AGE-SECRET-KEY-1...` /
//! `age1...`) when explicitly requested via
//! [`AgeGenerateAlgorithm::X25519`], drawing the secret from the operating
//! system CSPRNG. [`identity_to_recipient`] derives the recipient from an
//! identity. A caller-supplied identity or recipient is parsed, and only
//! `mlkem768x25519` and `X25519` are accepted.
//!
//! Native identity strings, encryption plaintext copies, and the decrypt output
//! buffer are wrapped in [`Zeroizing`] and wiped on drop, including failure
//! paths that return before the bytes are handed to JavaScript. The copy that
//! reaches the V8 heap cannot be zeroized in place. No secret is logged or
//! included in an error message; the fixed messages below never contain input
//! bytes.
//!
//! # Randomness and panics
//!
//! Every random value comes from the operating system CSPRNG through the
//! backend's `getrandom` use: identity generation, the file key, and the payload
//! nonce. There is no `Math.random`, time-based, or other weaker fallback. An
//! entropy failure is reported as [`AgeErrorCode::Random`]; it never substitutes
//! predictable bytes. The backend returns that error instead of panicking. This
//! module does not contain unexpected panics from the backend; a panic would
//! unwind through the host op and reach V8 as a runtime abort rather than an
//! `VAEL_AGE_*` error, which is why the code keeps only the documented calls in
//! that path.
//!
//! # Limits and allocation
//!
//! The public module accepts at most [`MAX_PLAINTEXT_BYTES`] of plaintext, a
//! ciphertext of at most [`MAX_CIPHERTEXT_BYTES`], and identity or recipient
//! text of at most [`MAX_KEY_TEXT_BYTES`] bytes. Decryption parses a header of
//! at most [`MAX_HEADER_BYTES`], at most [`MAX_STANZAS`] recipient stanzas, a
//! stanza body of at most [`MAX_STANZA_BODY_BYTES`], and a recovered plaintext
//! of at most [`MAX_PLAINTEXT_BYTES`]. The host bounds key text and byte inputs
//! **before** copying them, and the decryption options bound the plaintext
//! **while** chunks are authenticated and written, not after the fact. The core
//! functions use checked arithmetic, a bounded writer, and the backend's
//! explicit read limits; a refused output write is reported as
//! [`AgeErrorCode::Limit`]. Allocation failure inside a fallible reservation
//! (`try_reserve` / `try_reserve_exact`, or a failed V8 backing-store creation)
//! is [`AgeErrorCode::Internal`] with the fixed message `"allocation failed"`.
//! [`AgeErrorCode::Limit`] is reserved for a documented size-bound violation.
//!
//! That mapping is best effort, not a guarantee. The JavaScript wrapper, V8, the
//! backend, and the Rust allocator allocate too, and an allocation failure
//! inside any of them can abort the process or raise an error the module cannot
//! catch, so recovery from out-of-memory is not guaranteed. The whole ciphertext
//! is bounded before the backend parses it, so header memory is bounded by that
//! limit. A valid external age file with an unusually large header (more than
//! [`MAX_HEADER_BYTES`], more than [`MAX_STANZAS`] stanzas, or a ciphertext
//! above [`MAX_CIPHERTEXT_BYTES`]) is rejected; this is a vaeljs limit, not an
//! age format limit.
//!
//! # Authentication
//!
//! The backend authenticates the header MAC before it decrypts any payload and
//! authenticates each STREAM chunk with ChaCha20-Poly1305. A wrong identity,
//! changed header, changed ciphertext, or truncated file returns an error; this
//! module returns plaintext only from a successful authenticated decryption. A
//! failed decryption never returns partially authenticated plaintext.
//!
//! An X25519 recipient public key of low order makes every X25519 shared secret
//! all zero, so it cannot be encrypted to. [`encrypt`] reports that as
//! [`AgeErrorCode::Recipient`]. The backend has no typed error for it and
//! returns [`neotales_age::AgeError::Crypto`] with a fixed message; see
//! [`X25519_ALL_ZERO_SHARED_SECRET`] for the narrow match and its stability
//! dependency. Other backend cryptographic failures stay
//! [`AgeErrorCode::Internal`].
//!
//! # JavaScript contract
//!
//! The module object is installed in the realm before user code runs and is
//! exposed as `Vael.getBuiltInModule("vael:age")` and
//! `import ... from "vael:age"`. Both paths share one frozen module object
//! and one set of function objects. The module is available in every runtime;
//! there is no secure-context or TLS gate.
//!
//! `generateIdentity(options?)` accepts an optional `{ algorithm }` object
//! (defaulting to `"mlkem768x25519"`; `"x25519"` is also accepted) and returns
//! a fresh `{ identity, recipient }` object with two strings.
//! `identityToRecipient()` takes one identity string and returns one recipient
//! string. `encrypt()` takes a recipient string and a `Uint8Array` plaintext
//! and returns a `Uint8Array` ciphertext. `decrypt()` takes an identity string
//! and a `Uint8Array` ciphertext and returns a `Uint8Array` plaintext.
//! `inspect()` takes a `Uint8Array` ciphertext and returns header metadata
//! without decrypting the payload. Every function
//! is synchronous and returns no `Promise`; a call does its work on the thread
//! that runs the realm, so a large payload blocks that thread until the call
//! returns. There is no callback form and none is reserved.
//!
//! **`vael:age` is intentionally synchronous.** Payloads near the 8 MiB cap
//! should be offloaded to a `Worker` (`node:worker_threads`) so the calling
//! isolate stays responsive. A later asynchronous surface, if added, will use a
//! real nonblocking path and `Promise`-based results, and will be additive
//! rather than a change to these functions.
//!
//! The host ops return a result object rather than throwing. The module wrapper,
//! which captured `Error`, `TypeError`, and `Object.defineProperty` before user
//! code ran, turns a failure into the documented exception and defines `code`
//! as an own property. A wrong argument type or wrong argument count throws
//! `TypeError`. Every other failure throws `Error` with one of the stable codes
//! in [`AgeErrorCode`]. This is not isolation from other code in the same
//! realm, which can still read the arguments and return values it handles.
//!
//! # Scope
//!
//! This slice implements [`generate_identity`], [`identity_to_recipient`],
//! [`encrypt`], [`decrypt`], and [`inspect`], for `mlkem768x25519`, `X25519`,
//! and binary age v1. It is not a general age command, a key store, a key
//! management system, or an age plugin host. It does not read or write files,
//! does not provide ASCII armor, does not accept passphrases, SSH keys, plugins,
//! or tagged P-256 recipients, and is not a permission
//! or isolation boundary. Asynchronous APIs are future work; nothing here wraps
//! blocking work in an already-settled `Promise` to look async, because that
//! would be a fake asynchronous API.

use std::io::{self, Cursor, Write};
use std::slice;

use zeroize::Zeroizing;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use deno_core::op2;
use deno_core::v8;
use neotales_age::AgeError as AgeCrateError;
use neotales_age::{
    AgeDecryptReader, AgeFile, AgeIdentity, AgeKey, AgeReadOptions, AgeRecipient, PostQuantumStatus,
};

/// Largest plaintext accepted by the public module.
pub(crate) const MAX_PLAINTEXT_BYTES: usize = 8 * 1024 * 1024;
/// Largest complete binary age file accepted by the public module.
///
/// This leaves room for the header and the per-chunk authentication tags of an
/// age file whose plaintext is at the public bound. It is a vaeljs limit; a valid
/// external age file with a much larger header can exceed it.
pub(crate) const MAX_CIPHERTEXT_BYTES: usize = MAX_PLAINTEXT_BYTES + 1024 * 1024;
/// Longest identity or recipient text accepted, in UTF-8 bytes, before trimming.
pub(crate) const MAX_KEY_TEXT_BYTES: usize = 4096;
/// Largest textual age header accepted, including the footer.
pub(crate) const MAX_HEADER_BYTES: usize = 64 * 1024;
/// Largest number of recipient stanzas accepted in one header.
pub(crate) const MAX_STANZAS: usize = 1024;
/// Largest decoded body of one recipient stanza accepted.
pub(crate) const MAX_STANZA_BODY_BYTES: usize = 64 * 1024;

/// The first line of every binary age v1 file.
const BINARY_MAGIC: &[u8] = b"age-encryption.org/v1\n";

/// The backend's exact message for a low-order X25519 recipient.
///
/// `neotales-age` 0.1 has no typed low-order-recipient variant:
/// [`neotales_age::AgeError::Crypto`] carries a `&'static str`, and
/// `recipient::wrap_x25519` produces this text when the shared secret is all
/// zero. The encrypt path reclassifies this one message as a recipient error
/// because the recipient is the caller's input there. Every other `Crypto`
/// failure stays [`AgeErrorCode::Internal`], so a primitive or allocation
/// failure is not misreported as a bad recipient. If the backend changes the
/// text, the error deliberately falls back to `VAEL_AGE_INTERNAL`; the public
/// JavaScript regression test pins the current behaviour.
const X25519_ALL_ZERO_SHARED_SECRET: &str = "X25519 produced an all-zero shared secret";

/// Size bounds used by the core and overridable in unit tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AgeLimits {
    pub(crate) max_plaintext: usize,
    pub(crate) max_ciphertext: usize,
}

impl Default for AgeLimits {
    fn default() -> Self {
        Self {
            max_plaintext: MAX_PLAINTEXT_BYTES,
            max_ciphertext: MAX_CIPHERTEXT_BYTES,
        }
    }
}

/// Stable machine-readable failure category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AgeErrorCode {
    /// An argument has the wrong type, shape, or value.
    Type,
    /// The identity text is not a valid age identity.
    Identity,
    /// The recipient text is not a valid age recipient, or its X25519
    /// public key is a low-order point.
    Recipient,
    /// The key is valid age but not `mlkem768x25519` or `X25519` and fits the
    /// key-text bound. Other unsupported formats have their own code; an
    /// armored file is [`AgeErrorCode::Format`].
    Unsupported,
    /// The file is truncated, names an unknown format, or is otherwise
    /// malformed. Passphrase-encrypted files are reported here.
    Format,
    /// No supplied identity matched a syntactically valid age file.
    IdentityMismatch,
    /// A header MAC or payload authentication tag did not verify.
    Authentication,
    /// The view is detached or out of bounds.
    Detached,
    /// An input or output exceeded a documented bound.
    Limit,
    /// The operating system CSPRNG failed.
    Random,
    /// The backend reported an unexpected failure, or a fallible allocation failed.
    Internal,
}

impl AgeErrorCode {
    /// The value exposed as the JavaScript error's `code` property.
    ///
    /// [`AgeErrorCode::Type`] has no code: the wrapper throws `TypeError`
    /// instead, matching the documented contract.
    pub(crate) fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::Type => return None,
            Self::Identity => "VAEL_AGE_IDENTITY",
            Self::Recipient => "VAEL_AGE_RECIPIENT",
            Self::Unsupported => "VAEL_AGE_UNSUPPORTED",
            Self::Format => "VAEL_AGE_FORMAT",
            Self::IdentityMismatch => "VAEL_AGE_IDENTITY_MISMATCH",
            Self::Authentication => "VAEL_AGE_AUTH",
            Self::Detached => "VAEL_AGE_DETACHED",
            Self::Limit => "VAEL_AGE_LIMIT",
            Self::Random => "VAEL_AGE_RANDOM",
            Self::Internal => "VAEL_AGE_INTERNAL",
        })
    }

    /// The JavaScript error class used for this failure.
    pub(crate) fn js_class(self) -> &'static str {
        match self {
            Self::Type => "TypeError",
            _ => "Error",
        }
    }
}

/// A failure safe to describe without echoing identity, recipient, plaintext,
/// or ciphertext bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AgeError {
    code: AgeErrorCode,
    message: &'static str,
}

impl AgeError {
    fn new(code: AgeErrorCode) -> Self {
        Self {
            code,
            message: code.default_message(),
        }
    }

    fn with_message(code: AgeErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }

    fn limit() -> Self {
        Self::new(AgeErrorCode::Limit)
    }

    /// Fallible reservation or V8 backing-store allocation failed.
    ///
    /// This is not a size-bound violation. [`AgeErrorCode::Limit`] stays reserved
    /// for the documented plaintext, ciphertext, header, and key-text caps.
    fn allocation() -> Self {
        Self::with_message(AgeErrorCode::Internal, "allocation failed")
    }

    fn type_error(message: &'static str) -> Self {
        Self::with_message(AgeErrorCode::Type, message)
    }

    pub(crate) fn code(self) -> AgeErrorCode {
        self.code
    }

    /// A fixed message. It never contains input bytes.
    pub(crate) fn message(self) -> &'static str {
        self.message
    }
}

impl AgeErrorCode {
    fn default_message(self) -> &'static str {
        match self {
            Self::Type => "invalid argument type or option",
            Self::Identity => "identity must be a valid age identity",
            Self::Recipient => "recipient must be a valid age recipient",
            Self::Unsupported => {
                "unsupported age key type or file format; this module supports mlkem768x25519, X25519, and binary age v1 only"
            }
            Self::Format => "malformed, truncated, or unsupported age file",
            Self::IdentityMismatch => "no supplied identity matches this age file",
            Self::Authentication => "age file authentication failed",
            Self::Detached => "input is detached or out of bounds",
            Self::Limit => "input or output exceeds the vael:age size limit",
            Self::Random => "operating system random number generator failed",
            Self::Internal => "age operation failed",
        }
    }
}

/// age STREAM chunk size. One Poly1305 tag is appended per chunk.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
/// ChaCha20-Poly1305 tag appended to each STREAM chunk.
const STREAM_TAG_BYTES: usize = 16;
/// Payload nonce written after the textual header.
const PAYLOAD_NONCE_BYTES: usize = 16;
/// Spare capacity below which shrinking would cost more than it saves.
const SHRINK_SPARE_BYTES: usize = 4096;

/// A `Vec` writer that refuses to grow past `max` and uses exact reservation.
struct BoundedVec {
    bytes: Zeroizing<Vec<u8>>,
    max: usize,
}

impl BoundedVec {
    /// Reserve `capacity` up front so later writes do not geometrically double.
    ///
    /// `capacity` is clamped to `max`. A reservation failure is an allocation
    /// error, not a size-limit error.
    fn try_with_capacity(capacity: usize, max: usize) -> Result<Self, AgeError> {
        let mut bytes = Zeroizing::new(Vec::new());
        let reserve = capacity.min(max);
        if reserve > 0 {
            bytes
                .try_reserve_exact(reserve)
                .map_err(|_| AgeError::allocation())?;
        }
        Ok(Self { bytes, max })
    }

    fn try_into_inner(mut self) -> Result<Vec<u8>, AgeError> {
        // Shrink only when the pre-size overshot by a material amount. Copy into
        // a fallible exact allocation instead of `shrink_to_fit`, which can
        // abort on OOM outside `VAEL_AGE_INTERNAL`.
        let spare = self.bytes.capacity().saturating_sub(self.bytes.len());
        if spare > SHRINK_SPARE_BYTES {
            let len = self.bytes.len();
            let mut shrunk = Zeroizing::new(Vec::new());
            shrunk
                .try_reserve_exact(len)
                .map_err(|_| AgeError::allocation())?;
            shrunk.extend_from_slice(&self.bytes);
            self.bytes = shrunk;
        }
        Ok(std::mem::take(&mut *self.bytes))
    }
}

fn limit_io() -> io::Error {
    io::Error::other("vael:age output size limit")
}

fn alloc_io() -> io::Error {
    // `ErrorKind::OutOfMemory` carries no heap payload, so a failed
    // `try_reserve` does not allocate another error string to report itself.
    io::Error::from(io::ErrorKind::OutOfMemory)
}

fn is_alloc_io(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::OutOfMemory
}

/// Expected binary ciphertext size: header estimate + plaintext + one tag per chunk.
fn expected_ciphertext_len(plaintext_len: usize, hybrid: bool) -> usize {
    // X25519 stanza + MAC footer fits in 512 bytes. A hybrid stanza argument is
    // 1120 bytes of unpadded base64 (~1494) plus wrapped body lines; 4096 covers
    // one recipient without doubling an 8 MiB payload.
    let header: usize = if hybrid { 4096 } else { 512 };
    let chunks = plaintext_len.div_ceil(STREAM_CHUNK_BYTES).max(1);
    header
        .saturating_add(PAYLOAD_NONCE_BYTES)
        .saturating_add(plaintext_len)
        .saturating_add(chunks.saturating_mul(STREAM_TAG_BYTES))
}

impl Write for BoundedVec {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let new_length = self
            .bytes
            .len()
            .checked_add(data.len())
            .ok_or_else(limit_io)?;
        if new_length > self.max {
            return Err(limit_io());
        }
        let spare = self.bytes.capacity().saturating_sub(self.bytes.len());
        if data.len() > spare {
            self.bytes
                .try_reserve_exact(data.len())
                .map_err(|_| alloc_io())?;
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Algorithm selection for [`generate_identity_with_algorithm`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum AgeGenerateAlgorithm {
    /// Post-quantum hybrid ML-KEM-768 + X25519 (`age1pq1...` / `AGE-SECRET-KEY-PQ-1...`).
    #[default]
    MlKem768X25519,
    /// Legacy classical X25519 (`age1...` / `AGE-SECRET-KEY-1...`).
    X25519,
}

/// Metadata parsed from a binary age v1 header without decrypting the payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AgeHeaderInspection {
    pub(crate) post_quantum_status: &'static str,
    pub(crate) is_post_quantum: bool,
    pub(crate) stanza_types: Vec<String>,
    pub(crate) stanza_count: usize,
}

fn is_supported_kind(kind: &str) -> bool {
    matches!(kind, "mlkem768x25519" | "X25519")
}

/// Parse an `mlkem768x25519` or `X25519` identity, rejecting other valid age key kinds.
///
/// `text` is trimmed at the ends. The length bound is checked before trimming so
/// a huge padded string is refused before it is copied further.
/// Recognized identity text this module will not use.
///
/// SSH/PEM private keys (`-----BEGIN …`) and Bech32 identities whose HRP is
/// `AGE-SECRET-KEY-` but neither the X25519 nor the hybrid HRP are reported as
/// [`AgeErrorCode::Unsupported`]. Unrecognized text stays [`AgeErrorCode::Identity`].
fn recognized_unsupported_identity(text: &str) -> bool {
    let text = text.trim();
    if text.starts_with("-----BEGIN ") {
        return true;
    }
    // BIP-173 / age: the Bech32 separator is the last '1', not the first.
    let Some((hrp, _)) = text.rsplit_once('1') else {
        return false;
    };
    hrp.starts_with("AGE-SECRET-KEY-") && hrp != "AGE-SECRET-KEY-" && hrp != "AGE-SECRET-KEY-PQ-"
}

/// Recognized recipient text this module will not use.
///
/// Other `age1*` HRPs and OpenSSH recipient lines are
/// [`AgeErrorCode::Unsupported`]. Unrecognized text stays
/// [`AgeErrorCode::Recipient`].
fn recognized_unsupported_recipient(text: &str) -> bool {
    let text = text.trim();
    if text.starts_with("ssh-ed25519 ")
        || text.starts_with("ssh-rsa ")
        || text.starts_with("ecdsa-sha2-")
    {
        return true;
    }
    let Some((hrp, data)) = text.rsplit_once('1') else {
        return false;
    };
    if !(hrp.starts_with("age") && hrp != "age" && hrp != "age1pq") {
        return false;
    }
    // Only a syntactically valid Bech32 recipient is an unsupported key type.
    // A malformed charset or checksum is an invalid recipient, not unsupported.
    is_valid_bech32(hrp, data)
}

const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
const BECH32_GENERATORS: [u32; 5] = [
    0x3b6a_57b2,
    0x2650_8e6d,
    0x1ea1_19fa,
    0x3d42_33dd,
    0x2a14_62b3,
];

fn bech32_polymod_step(mut chk: u32, value: u8) -> u32 {
    let top = chk >> 25;
    chk = ((chk & 0x01ff_ffff) << 5) ^ u32::from(value);
    for (bit, generator) in BECH32_GENERATORS.iter().enumerate() {
        if (top >> bit) & 1 == 1 {
            chk ^= generator;
        }
    }
    chk
}

fn bech32_value(byte: u8) -> Option<u8> {
    BECH32_CHARSET
        .iter()
        .position(|&candidate| candidate == byte)
        .map(|index| index as u8)
}

/// BIP-173 Bech32 checksum over `hrp` and `data`, without the 90-character
/// limit. age hybrid recipients are longer than that limit.
fn is_valid_bech32(hrp: &str, data: &str) -> bool {
    if hrp.is_empty() || hrp.len() > 83 || data.len() < 6 {
        return false;
    }
    if !hrp
        .bytes()
        .all(|byte| (33..=126).contains(&byte) && !byte.is_ascii_uppercase())
    {
        return false;
    }
    let mut checksum = 1u32;
    for byte in hrp.bytes() {
        checksum = bech32_polymod_step(checksum, byte >> 5);
    }
    checksum = bech32_polymod_step(checksum, 0);
    for byte in hrp.bytes() {
        checksum = bech32_polymod_step(checksum, byte & 31);
    }
    for &byte in data.as_bytes() {
        let Some(value) = bech32_value(byte) else {
            return false;
        };
        checksum = bech32_polymod_step(checksum, value);
    }
    checksum == 1
}

fn parse_identity(text: &str) -> Result<AgeIdentity, AgeError> {
    if text.len() > MAX_KEY_TEXT_BYTES {
        return Err(AgeError::new(AgeErrorCode::Identity));
    }
    if recognized_unsupported_identity(text) {
        return Err(AgeError::new(AgeErrorCode::Unsupported));
    }
    let identity = match AgeIdentity::from_private_key(text.trim()) {
        Ok(identity) => identity,
        Err(AgeCrateError::Unsupported(_)) => {
            return Err(AgeError::new(AgeErrorCode::Unsupported));
        }
        Err(_) => return Err(AgeError::new(AgeErrorCode::Identity)),
    };
    if !is_supported_kind(identity.kind()) {
        return Err(AgeError::new(AgeErrorCode::Unsupported));
    }
    Ok(identity)
}

/// Parse an `mlkem768x25519` or `X25519` recipient, rejecting other valid age key kinds.
fn parse_recipient(text: &str) -> Result<AgeRecipient, AgeError> {
    if text.len() > MAX_KEY_TEXT_BYTES {
        return Err(AgeError::new(AgeErrorCode::Recipient));
    }
    if recognized_unsupported_recipient(text) {
        return Err(AgeError::new(AgeErrorCode::Unsupported));
    }
    let recipient = AgeRecipient::from_public_key(text.trim()).map_err(|_| {
        if recognized_unsupported_recipient(text) {
            AgeError::new(AgeErrorCode::Unsupported)
        } else {
            AgeError::new(AgeErrorCode::Recipient)
        }
    })?;
    if !is_supported_kind(recipient.kind()) {
        return Err(AgeError::new(AgeErrorCode::Unsupported));
    }
    if recipient.kind() == "mlkem768x25519" {
        let bytes = recipient
            .hybrid_public_key_bytes()
            .map_err(|_| AgeError::new(AgeErrorCode::Recipient))?;
        if bytes.len() != 1216 {
            return Err(AgeError::new(AgeErrorCode::Recipient));
        }
        let mut share = [0u8; 32];
        share.copy_from_slice(&bytes[1184..1216]);
        if is_low_order_x25519_share(&share) {
            return Err(AgeError::new(AgeErrorCode::Recipient));
        }
    }
    Ok(recipient)
}

/// Generate a new post-quantum ML-KEM-768 + X25519 identity and its recipient.
///
/// The backend draws the secret from the operating system CSPRNG and returns
/// [`neotales_age::AgeError::Random`] if it fails; it does not panic.
#[allow(dead_code)]
pub(crate) fn generate_identity() -> Result<(Zeroizing<String>, String), AgeError> {
    generate_identity_with_algorithm(AgeGenerateAlgorithm::default())
}

/// Generate a new identity and its recipient for the chosen algorithm.
pub(crate) fn generate_identity_with_algorithm(
    algorithm: AgeGenerateAlgorithm,
) -> Result<(Zeroizing<String>, String), AgeError> {
    let key = match algorithm {
        AgeGenerateAlgorithm::MlKem768X25519 => AgeKey::generate(),
        AgeGenerateAlgorithm::X25519 =>
        {
            #[allow(deprecated)]
            AgeKey::generate_x25519()
        }
    }
    .map_err(map_random_error)?;
    Ok((Zeroizing::new(key.private_key), key.public_key))
}

/// Derive the recipient for an `mlkem768x25519` or `X25519` identity.
pub(crate) fn identity_to_recipient(identity: &str) -> Result<String, AgeError> {
    let identity = parse_identity(identity)?;
    let recipient = identity
        .recipient()
        .map_err(|_| AgeError::new(AgeErrorCode::Internal))?;
    recipient
        .to_public_key()
        .map_err(|_| AgeError::new(AgeErrorCode::Internal))
}

/// Encrypt `plaintext` to one `mlkem768x25519` or `X25519` recipient as a binary age v1 file.
///
/// Inputs are checked before allocation. The writer enforces
/// [`AgeLimits::max_ciphertext`] while the backend streams the header and
/// payload, so oversize output fails without buffering the whole result first.
pub(crate) fn encrypt(
    recipient: &str,
    plaintext: impl Into<Zeroizing<Vec<u8>>>,
    limits: AgeLimits,
) -> Result<Vec<u8>, AgeError> {
    // Wrap before the size check so an over-limit plaintext is wiped on the
    // early return, including when the caller already handed us a `Vec`.
    let plaintext = plaintext.into();
    if plaintext.len() > limits.max_plaintext {
        return Err(AgeError::limit());
    }
    let recipient = parse_recipient(recipient)?;
    let hybrid = recipient.kind() == "mlkem768x25519";
    let mut input = Cursor::new(plaintext);
    let capacity = expected_ciphertext_len(input.get_ref().len(), hybrid);
    let mut output = BoundedVec::try_with_capacity(capacity, limits.max_ciphertext)?;
    AgeFile::encrypt_reader(&mut input, &mut output, slice::from_ref(&recipient))
        .map_err(map_encrypt_error)?;
    output.try_into_inner()
}

/// Decrypt a binary age v1 file with one X25519 identity.
///
/// The ciphertext bound is checked before parsing. The backend then verifies the
/// header MAC and each payload tag, and the configured payload limit is enforced
/// while chunks are recovered, so the plaintext cannot grow past
/// [`AgeLimits::max_plaintext`] before the limit is reported. On any failure no
/// plaintext is returned.
pub(crate) fn decrypt(
    identity: &str,
    ciphertext: Vec<u8>,
    limits: AgeLimits,
) -> Result<Vec<u8>, AgeError> {
    if ciphertext.len() > limits.max_ciphertext {
        return Err(AgeError::limit());
    }
    let identity = parse_identity(identity)?;
    if !ciphertext.starts_with(BINARY_MAGIC) {
        // This slice is binary-only. The backend would auto-detect ASCII armor,
        // but armor has a different expansion profile and is not promised here.
        return Err(AgeError::new(AgeErrorCode::Format));
    }
    // Defense-in-depth for `neotales-age` 0.1. Its `mlkem768x25519` decapsulation
    // delegates to `hpke`/`x-wing`, which does not reject a non-contributory
    // X25519 share: a low-order `enc[1088..1120]` yields an all-zero X25519
    // shared secret instead of a header failure. age/C2SP requires the failure,
    // so pre-screen the header bytes and report it as a format error before the
    // backend sees the file.
    //
    // The pre-screen is fail-closed for the whole file, not per stanza. If any
    // `mlkem768x25519` stanza argument has a low-order X25519 share, decryption
    // returns [`AgeErrorCode::Format`] before header MAC verification or stanza
    // selection. A file that also contains a valid stanza for the supplied
    // identity is therefore rejected here even though the backend would skip an
    // unauthenticated low-order stanza and continue. This is intentional: the
    // module does not attempt to decrypt a header that contains a disallowed
    // public share.
    if header_has_low_order_mlkem768x25519_share(&ciphertext)? {
        return Err(AgeError::new(AgeErrorCode::Format));
    }
    // `AgeReadOptions` is `#[non_exhaustive]` in neotales-age 0.1.
    let mut options = AgeReadOptions::default();
    options.max_header_bytes = MAX_HEADER_BYTES;
    options.max_stanzas = MAX_STANZAS;
    options.max_stanza_body_bytes = MAX_STANZA_BODY_BYTES;
    options.max_payload_bytes = limits.max_plaintext;
    // Pre-size to the ciphertext length capped at the plaintext bound. The
    // recovered plaintext cannot exceed that, and an exact reservation avoids
    // the geometric growth a streaming writer would otherwise do.
    let reserve = ciphertext.len().min(limits.max_plaintext);
    let mut output = BoundedVec::try_with_capacity(reserve, limits.max_plaintext)?;
    let mut reader = match AgeDecryptReader::new_with_options(
        Cursor::new(ciphertext.as_slice()),
        slice::from_ref(&identity),
        options,
    ) {
        Ok(reader) => reader,
        Err(AgeCrateError::NoMatchingIdentity) if header_is_scrypt(&ciphertext, options) => {
            return Err(AgeError::new(AgeErrorCode::Format));
        }
        Err(error) => return Err(map_decrypt_error(&error)),
    };
    match io::copy(&mut reader, &mut output) {
        Ok(_) => output.try_into_inner(),
        Err(error) => Err(map_reader_io(error)),
    }
}

/// Inspect a binary age v1 header without decrypting the payload.
pub(crate) fn inspect(
    ciphertext: Vec<u8>,
    limits: AgeLimits,
) -> Result<AgeHeaderInspection, AgeError> {
    if ciphertext.len() > limits.max_ciphertext {
        return Err(AgeError::limit());
    }
    if !ciphertext.starts_with(BINARY_MAGIC) {
        return Err(AgeError::new(AgeErrorCode::Format));
    }
    // `AgeReadOptions` is `#[non_exhaustive]` in neotales-age 0.1.
    let mut options = AgeReadOptions::default();
    options.max_header_bytes = MAX_HEADER_BYTES;
    options.max_stanzas = MAX_STANZAS;
    options.max_stanza_body_bytes = MAX_STANZA_BODY_BYTES;
    options.max_payload_bytes = limits.max_plaintext;
    let inspection = AgeFile::inspect_with_options(&ciphertext, options)
        .map_err(|error| map_decrypt_error(&error))?;
    let (post_quantum_status, is_post_quantum) = match inspection.post_quantum {
        PostQuantumStatus::Yes => ("yes", true),
        PostQuantumStatus::No => ("no", false),
        PostQuantumStatus::Unknown => ("unknown", false),
        _ => ("unknown", false),
    };
    let stanza_count = inspection.stanza_types.len();
    Ok(AgeHeaderInspection {
        post_quantum_status,
        is_post_quantum,
        stanza_types: inspection.stanza_types,
        stanza_count,
    })
}

/// Whether the parsed header contains a scrypt stanza.
///
/// Called only after an identity mismatch, so the extra header parse is not on
/// the success path. A header that cannot be inspected is not reported as
/// scrypt; the original identity-mismatch result stands.
fn header_is_scrypt(ciphertext: &[u8], options: AgeReadOptions) -> bool {
    AgeFile::inspect_with_options(ciphertext, options)
        .is_ok_and(|inspection| inspection.stanza_types.iter().any(|kind| kind == "scrypt"))
}

/// The seven Curve25519 u-coordinates of order dividing 8 that fit in 32 bytes.
///
/// X25519 clears bit 255 of its 32-byte input before it treats it as a field
/// element (RFC 7748 §5), so `u[31] |= 0x80` is the same point as `u` with the
/// bit clear. These are the canonical little-endian encodings (bit 255 clear) of
/// the low-order points listed at <https://cr.yp.to/ecdh.html>; they are the same
/// seven values as `curve25519_dalek::constants::X25519_LOW_ORDER_POINTS`.
///
/// The clamped X25519 scalar is a multiple of 8, and each of these points has
/// order dividing 8, so multiplying by it yields the all-zero output. age forbids
/// that for the X25519 share of an `mlkem768x25519` stanza, so a share equal to
/// one of these (after masking bit 255) is a header failure.
///
/// The commonly cited twelve encodings are these five residues (`0`, `1`, the
/// two order-8 points, and `p - 1`) plus their `p + x` duplicates. Because
/// `p = 2^255 - 19`, `p + x < 2^255` only when `x < 19`, and the only low-order
/// residues below 19 are `0` and `1`. So the complete set of 32-byte inputs that
/// decode to a low-order point is exactly these seven: `0`, `1`, `A`, `B`,
/// `p - 1`, `p`, and `p + 1`.
const LOW_ORDER_X25519_SHARES: [[u8; 32]; 7] = [
    // 0
    [0x00; 32],
    // 1
    [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00,
    ],
    // 325606250916557431795983626356110631294008115727848805560023387167927233504
    [
        0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f, 0xc4,
        0x6a, 0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16, 0x5f, 0x49,
        0xb8, 0x00,
    ],
    // 39382357235489614581723060781553021112529911719440698176882885853963445705823
    [
        0x5f, 0x9c, 0x95, 0xbc, 0xa3, 0x50, 0x8c, 0x24, 0xb1, 0xd0, 0xb1, 0x55, 0x9c, 0x83, 0xef,
        0x5b, 0x04, 0x44, 0x5c, 0xc4, 0x58, 0x1c, 0x8e, 0x86, 0xd8, 0x22, 0x4e, 0xdd, 0xd0, 0x9f,
        0x11, 0x57,
    ],
    // p - 1 = 2^255 - 20
    [
        0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
    // p = 2^255 - 19
    [
        0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
    // p + 1 = 2^255 - 18
    [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ],
];

/// Whether a 32-byte X25519 share is a Curve25519 low-order point.
///
/// Bit 255 is masked first, exactly as X25519 does before using the input as a
/// field element, so the `u[31] |= 0x80` encodings of the same points are caught
/// too. Every candidate is compared over all 32 bytes and the results are OR'd
/// together with no early return; the shares are public header bytes, but a
/// fixed-cost comparison is simple to reason about and cannot be shortcut by an
/// unusual input.
fn is_low_order_x25519_share(share: &[u8; 32]) -> bool {
    let mut masked = *share;
    masked[31] &= 0x7f;
    let mut matched = 0u8;
    for candidate in &LOW_ORDER_X25519_SHARES {
        let mut diff = 0u8;
        for (left, right) in masked.iter().zip(candidate.iter()) {
            diff |= left ^ right;
        }
        // `diff == 0` iff this candidate matches; fold it into `matched` without
        // an early exit.
        matched |= u8::from(diff == 0);
    }
    matched != 0
}

/// Whether a binary age header carries an `mlkem768x25519` stanza whose trailing
/// 32-byte X25519 share (`enc[1088..1120]`) is a low-order point.
///
/// `enc` for `mlkem768x25519` is 1120 bytes: a 1088-byte ML-KEM-768 ciphertext
/// followed by the 32-byte X25519 ephemeral share (C2SP age). The header is
/// scanned line by line up to [`MAX_HEADER_BYTES`]; the leading `---` MAC line
/// ends the stanza region, so the binary payload is never inspected. A line that
/// is not a well-formed `-> mlkem768x25519 <base64>` stanza, or whose `enc` is
/// not 1120 bytes of unpadded standard base64, is left for the backend to
/// reject: this scan only pre-filters the one disallowed public input and must
/// not turn an unrelated malformed header into a different error.
fn decode_unpadded_fallible(argument: &str) -> Result<Vec<u8>, bool> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(argument.len()).map_err(|_| true)?;
    buf.resize(argument.len(), 0);
    match STANDARD_NO_PAD.decode_slice(argument, &mut buf) {
        Ok(written) => {
            buf.truncate(written);
            Ok(buf)
        }
        Err(_) => Err(false),
    }
}

fn header_has_low_order_mlkem768x25519_share(ciphertext: &[u8]) -> Result<bool, AgeError> {
    let Some(header) = ciphertext.strip_prefix(BINARY_MAGIC) else {
        return Ok(false);
    };
    let scan = &header[..header.len().min(MAX_HEADER_BYTES)];
    for line in scan.split(|&byte| byte == b'\n') {
        if line.starts_with(b"---") {
            break;
        }
        let Some(argument) = line.strip_prefix(b"-> mlkem768x25519 ") else {
            continue;
        };
        let Ok(argument) = std::str::from_utf8(argument) else {
            continue;
        };
        let enc = match decode_unpadded_fallible(argument) {
            Ok(enc) => enc,
            Err(true) => return Err(AgeError::allocation()),
            Err(false) => continue,
        };
        if enc.len() != 1120 {
            continue;
        }
        let mut share = [0u8; 32];
        share.copy_from_slice(&enc[1088..1120]);
        if is_low_order_x25519_share(&share) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn map_random_error(error: AgeCrateError) -> AgeError {
    match error {
        AgeCrateError::Random => AgeError::new(AgeErrorCode::Random),
        _ => AgeError::new(AgeErrorCode::Internal),
    }
}

fn map_encrypt_error(error: AgeCrateError) -> AgeError {
    match error {
        AgeCrateError::Random => AgeError::new(AgeErrorCode::Random),
        AgeCrateError::LimitExceeded(_) => AgeError::limit(),
        // The only writer is `BoundedVec`; its refusal is reported as an I/O
        // error by the backend's `map_err(AgeError::from)` calls.
        AgeCrateError::Io(error) if is_alloc_io(&error) => AgeError::allocation(),
        AgeCrateError::Io(_) => AgeError::limit(),
        AgeCrateError::InvalidKey(_)
        | AgeCrateError::MixedScrypt
        | AgeCrateError::InvalidWorkFactor
        | AgeCrateError::ScryptWorkFactorTooLarge(_) => AgeError::new(AgeErrorCode::Recipient),
        // A low-order X25519 recipient public key produces an all-zero shared
        // secret. The backend has no typed variant, so match its exact message.
        // This is narrow on purpose: other `Crypto` failures stay internal.
        AgeCrateError::Crypto(message) if message == X25519_ALL_ZERO_SHARED_SECRET => {
            AgeError::new(AgeErrorCode::Recipient)
        }
        AgeCrateError::InvalidFormat(_)
        | AgeCrateError::Unsupported(_)
        | AgeCrateError::Truncated
        | AgeCrateError::InvalidHeader(_)
        | AgeCrateError::InvalidMac
        | AgeCrateError::AuthenticationFailed
        | AgeCrateError::NoMatchingIdentity
        | AgeCrateError::Crypto(_)
        | AgeCrateError::PassphraseMissing { .. }
        | AgeCrateError::EmptyPassphrase
        | AgeCrateError::NoSecretKeys
        | AgeCrateError::NoRecipients
        | AgeCrateError::InvalidIdentityLine { .. }
        | AgeCrateError::MalformedRecipientLine { .. }
        | AgeCrateError::MissingPlugin { .. } => AgeError::new(AgeErrorCode::Internal),
        _ => AgeError::new(AgeErrorCode::Internal),
    }
}

fn map_reader_io(error: io::Error) -> AgeError {
    if is_alloc_io(&error) {
        return AgeError::allocation();
    }
    if let Some(age) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<AgeCrateError>())
    {
        return map_decrypt_error(age);
    }
    AgeError::new(AgeErrorCode::Internal)
}

fn map_decrypt_error(error: &AgeCrateError) -> AgeError {
    match error {
        AgeCrateError::InvalidMac | AgeCrateError::AuthenticationFailed => {
            AgeError::new(AgeErrorCode::Authentication)
        }
        AgeCrateError::NoMatchingIdentity => AgeError::new(AgeErrorCode::IdentityMismatch),
        AgeCrateError::InvalidFormat(_)
        | AgeCrateError::Unsupported(_)
        | AgeCrateError::Truncated
        | AgeCrateError::InvalidHeader(_)
        | AgeCrateError::MixedScrypt
        | AgeCrateError::InvalidWorkFactor
        | AgeCrateError::ScryptWorkFactorTooLarge(_) => AgeError::new(AgeErrorCode::Format),
        AgeCrateError::LimitExceeded(_) => AgeError::limit(),
        AgeCrateError::Random => AgeError::new(AgeErrorCode::Random),
        AgeCrateError::InvalidKey(_)
        | AgeCrateError::Crypto(_)
        | AgeCrateError::PassphraseMissing { .. }
        | AgeCrateError::EmptyPassphrase
        | AgeCrateError::NoSecretKeys
        | AgeCrateError::NoRecipients
        | AgeCrateError::InvalidIdentityLine { .. }
        | AgeCrateError::MalformedRecipientLine { .. }
        | AgeCrateError::MissingPlugin { .. }
        | AgeCrateError::Io(_) => AgeError::new(AgeErrorCode::Internal),
        _ => AgeError::new(AgeErrorCode::Internal),
    }
}

/// A validated `Uint8Array` argument, before its bytes are copied.
struct View<'s> {
    view: v8::Local<'s, v8::Uint8Array>,
    length: usize,
}

/// Validate a JavaScript value as a `Uint8Array` and read its length.
///
/// V8's internal type check is used directly, so `Symbol.hasInstance` and
/// `byteLength` getters written in JavaScript are never consulted. The view's
/// range, not its backing buffer, is what the later copy reads: an offset view
/// copies only its own bytes. A detached view is rejected rather than treated
/// as an empty one. Resizable and shared backing buffers are accepted; no
/// JavaScript runs between reading the length and copying, so a resizable buffer
/// cannot change size in between. V8 exposes a view of a resizable buffer that
/// shrank until the view is out of bounds as a zero-length view, so such a view
/// is encrypted as empty bytes rather than rejected; no stale memory is read.
fn checked_view<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<View<'s>, AgeError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(AgeError::new(AgeErrorCode::Type));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(AgeError::new(AgeErrorCode::Detached));
    };
    if buffer.was_detached() {
        return Err(AgeError::new(AgeErrorCode::Detached));
    }
    let length = view.byte_length();
    Ok(View { view, length })
}

/// Copy the validated view's bytes into a new buffer.
///
/// The caller checks `length` against the relevant bound before this runs, so an
/// oversized input is rejected without allocating or copying it.
fn copy_view<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    view: &View<'s>,
) -> Result<Zeroizing<Vec<u8>>, AgeError> {
    if view.length == 0 {
        return Ok(Zeroizing::new(Vec::new()));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(view.length)
        .map_err(|_| AgeError::allocation())?;
    // Copy in chunks so the destination is filled by `extend_from_slice` into
    // reserved capacity instead of zero-filling the whole payload first.
    // The scratch chunk is zeroized on every return, including a detached view.
    const CHUNK: usize = 64 * 1024;
    let Some(buffer) = view.view.buffer(scope) else {
        return Err(AgeError::new(AgeErrorCode::Detached));
    };
    let base = view.view.byte_offset();
    let mut offset = 0usize;
    let mut chunk = Zeroizing::new([0u8; CHUNK]);
    while offset < view.length {
        let count = (view.length - offset).min(CHUNK);
        let start = base
            .checked_add(offset)
            .ok_or_else(|| AgeError::new(AgeErrorCode::Detached))?;
        let Some(subview) = v8::Uint8Array::new(scope, buffer, start, count) else {
            return Err(AgeError::new(AgeErrorCode::Detached));
        };
        let written = subview.copy_contents(&mut chunk[..count]);
        if written != count {
            return Err(AgeError::new(AgeErrorCode::Detached));
        }
        bytes.extend_from_slice(&chunk[..count]);
        offset += count;
    }
    Ok(bytes)
}

fn copied_vec(mut bytes: Zeroizing<Vec<u8>>) -> Vec<u8> {
    std::mem::take(&mut *bytes)
}

/// Copy at most the header window needed by [`inspect`].
///
/// The caller has already rejected a view longer than [`MAX_CIPHERTEXT_BYTES`].
/// Copying `min(len, BINARY_MAGIC + MAX_HEADER_BYTES)` keeps a 9 MiB `inspect`
/// from zero-filling and copying the payload. The extra magic-length bytes past
/// [`MAX_HEADER_BYTES`] let the header parser see `limit == max_header_bytes`
/// and report [`AgeErrorCode::Limit`] for an oversize header instead of
/// collapsing it into [`AgeErrorCode::Format`].
fn copy_inspect_prefix<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    view: &View<'s>,
) -> Result<Vec<u8>, AgeError> {
    let prefix = view
        .length
        .min(BINARY_MAGIC.len().saturating_add(MAX_HEADER_BYTES));
    if prefix == view.length {
        return Ok(copied_vec(copy_view(scope, view)?));
    }
    let Some(buffer) = view.view.buffer(scope) else {
        return Err(AgeError::new(AgeErrorCode::Detached));
    };
    let Some(subview) = v8::Uint8Array::new(scope, buffer, view.view.byte_offset(), prefix) else {
        return Err(AgeError::new(AgeErrorCode::Detached));
    };
    Ok(copied_vec(copy_view(
        scope,
        &View {
            view: subview,
            length: prefix,
        },
    )?))
}

/// Read a primitive JavaScript string, bounded before its bytes are copied.
///
/// `utf8_length` is V8's own count and does not run JavaScript. A value that is
/// not a string is a `TypeError`; a string above the key-text bound is `code`.
/// The trimmed form is what the parser sees; leading and trailing whitespace is
/// therefore allowed, but whitespace in the middle is not.
fn key_text<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    code: AgeErrorCode,
) -> Result<Zeroizing<String>, AgeError> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(AgeError::new(AgeErrorCode::Type));
    };
    if string.utf8_length(scope) > MAX_KEY_TEXT_BYTES {
        return Err(AgeError::new(code));
    }
    let text = string.to_rust_string_lossy(scope);
    if text.len() > MAX_KEY_TEXT_BYTES {
        // A lone surrogate can encode to more bytes than `utf8_length` reports.
        return Err(AgeError::new(code));
    }
    Ok(Zeroizing::new(text))
}

/// Create the null-prototype result object the JavaScript wrapper reads.
///
/// A null prototype means a script cannot intercept these property writes or
/// reads through `Object.prototype`.
fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::String::new(scope, name) else {
        return;
    };
    object.create_data_property(scope, key.into(), value);
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    let Some(value) = v8::String::new(scope, value) else {
        return;
    };
    set(scope, object, name, value.into());
}

/// Wrap a Rust byte vector as a `Uint8Array` that owns its backing store.
fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    // Hand the `Vec` over directly. `into_boxed_slice` would reallocate whenever
    // `capacity > len`; the backing-store path uses `len` as the byte length and
    // frees the original allocation on drop, so a tight pre-size is not copied.
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes);
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: AgeError,
) {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    set_string(scope, object, "name", error.code().js_class());
    if let Some(code) = error.code().as_str() {
        set_string(scope, object, "code", code);
    }
    set_string(scope, object, "message", error.message());
}

/// Turn a Rust byte result into `{ ok: true, value }` or `{ ok: false, ... }`.
fn bytes_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Vec<u8>, AgeError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(bytes) => match bytes_to_v8(scope, bytes) {
            Some(value) => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                set(scope, object, "value", value.into());
            }
            None => set_failure(scope, object, AgeError::allocation()),
        },
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

/// Turn a Rust string result into `{ ok: true, value }` or `{ ok: false, ... }`.
fn string_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<String, AgeError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(value) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set_string(scope, object, "value", &value);
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

/// Turn the identity pair into `{ ok: true, identity, recipient }` or a failure.
fn identity_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<(Zeroizing<String>, String), AgeError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok((identity, recipient)) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set_string(scope, object, "identity", &identity);
            set_string(scope, object, "recipient", &recipient);
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

/// Realm-intrinsic `Object.prototype`, captured without reading `globalThis.Object`.
///
/// `v8::Object::new` uses the context's intrinsic object constructor, not the
/// mutable global property. Replacing `globalThis.Object` with a `Proxy` therefore
/// runs no JavaScript traps during `generateIdentity` option validation.
fn plain_object_prototype<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, AgeError> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or_else(|| AgeError::new(AgeErrorCode::Internal))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    descriptor: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, AgeError> {
    let key = v8::String::new(scope, name).ok_or_else(|| AgeError::new(AgeErrorCode::Internal))?;
    if descriptor.has_own_property(scope, key.into()) != Some(true) {
        return Ok(None);
    }
    descriptor
        .get(scope, key.into())
        .map(Some)
        .ok_or_else(|| AgeError::new(AgeErrorCode::Type))
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    descriptor: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, AgeError> {
    match own_descriptor_field(scope, descriptor, name)? {
        Some(value) => Ok(value.is_true()),
        None => Ok(false),
    }
}

fn parse_generate_options<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<AgeGenerateAlgorithm, AgeError> {
    if value.is_undefined() {
        return Ok(AgeGenerateAlgorithm::default());
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(AgeError::type_error(
            "generateIdentity options must be a plain object",
        ));
    }
    let object = v8::Local::<v8::Object>::try_from(value)
        .map_err(|_| AgeError::type_error("generateIdentity options must be a plain object"))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(AgeError::type_error(
            "generateIdentity options must be a plain object",
        ));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(AgeError::type_error(
            "generateIdentity options must be a plain object with Object.prototype or a null prototype",
        ));
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(AgeError::new(AgeErrorCode::Type));
    };

    let mut algorithm = AgeGenerateAlgorithm::default();
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(AgeError::new(AgeErrorCode::Type));
        };
        if name_value.is_symbol() {
            return Err(AgeError::type_error(
                "generateIdentity options must not have symbol keys",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(AgeError::new(AgeErrorCode::Type));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(AgeError::new(AgeErrorCode::Type));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(AgeError::new(AgeErrorCode::Type));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(AgeError::type_error(
                "generateIdentity options must use enumerable string data properties only",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(AgeError::type_error(
                "generateIdentity options must not use getters or setters",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(AgeError::new(AgeErrorCode::Type));
        };
        let key = key_str.to_rust_string_lossy(scope);
        if key != "algorithm" {
            return Err(AgeError::type_error(
                "generateIdentity options only accept \"algorithm\"",
            ));
        }
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(AgeError::new(AgeErrorCode::Type));
        };
        if field_value.is_undefined() {
            continue;
        }
        let Ok(alg_str) = v8::Local::<v8::String>::try_from(field_value) else {
            return Err(AgeError::type_error(
                "algorithm must be \"mlkem768x25519\" or \"x25519\"",
            ));
        };
        if alg_str.utf8_length(scope) > 32 {
            return Err(AgeError::type_error(
                "algorithm must be \"mlkem768x25519\" or \"x25519\"",
            ));
        }
        algorithm = match alg_str.to_rust_string_lossy(scope).as_str() {
            "mlkem768x25519" => AgeGenerateAlgorithm::MlKem768X25519,
            "x25519" => AgeGenerateAlgorithm::X25519,
            _ => {
                return Err(AgeError::type_error(
                    "algorithm must be \"mlkem768x25519\" or \"x25519\"",
                ));
            }
        };
    }
    Ok(algorithm)
}

/// Turn an age header inspection into `{ ok: true, value }` or a failure.
fn inspection_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<AgeHeaderInspection, AgeError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(inspection) => {
            let value = response(scope);
            set_string(
                scope,
                value,
                "postQuantumStatus",
                inspection.post_quantum_status,
            );
            set(
                scope,
                value,
                "isPostQuantum",
                v8::Boolean::new(scope, inspection.is_post_quantum).into(),
            );
            let mut stanza_items = Vec::new();
            if stanza_items
                .try_reserve_exact(inspection.stanza_types.len())
                .is_err()
            {
                set_failure(scope, object, AgeError::allocation());
                return object.into();
            }
            for stanza_type in &inspection.stanza_types {
                let Some(item) = v8::String::new(scope, stanza_type) else {
                    set_failure(scope, object, AgeError::new(AgeErrorCode::Internal));
                    return object.into();
                };
                stanza_items.push(item.into());
            }
            let stanzas = v8::Array::new_with_elements(scope, &stanza_items);
            set(scope, value, "stanzaTypes", stanzas.into());
            set(
                scope,
                value,
                "stanzaCount",
                v8::Number::new(scope, inspection.stanza_count as f64).into(),
            );
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(scope, object, "value", value.into());
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

#[op2]
fn op_vael_age_generate_identity<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = parse_generate_options(scope, options).and_then(generate_identity_with_algorithm);
    identity_outcome(scope, result)
}

#[op2]
fn op_vael_age_identity_to_recipient<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    identity: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = key_text(scope, identity, AgeErrorCode::Identity)
        .and_then(|identity| identity_to_recipient(&identity));
    string_outcome(scope, result)
}

#[op2]
fn op_vael_age_encrypt<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    recipient: v8::Local<'s, v8::Value>,
    plaintext: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let limits = AgeLimits::default();
        let recipient = key_text(scope, recipient, AgeErrorCode::Recipient)?;
        let plaintext = checked_view(scope, plaintext)?;
        if plaintext.length > limits.max_plaintext {
            return Err(AgeError::limit());
        }
        let plaintext = copy_view(scope, &plaintext)?;
        encrypt(&recipient, plaintext, limits)
    })();
    bytes_outcome(scope, result)
}

#[op2]
fn op_vael_age_decrypt<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    identity: v8::Local<'s, v8::Value>,
    ciphertext: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let limits = AgeLimits::default();
        let identity = key_text(scope, identity, AgeErrorCode::Identity)?;
        let ciphertext = checked_view(scope, ciphertext)?;
        if ciphertext.length > limits.max_ciphertext {
            return Err(AgeError::limit());
        }
        let ciphertext = copied_vec(copy_view(scope, &ciphertext)?);
        decrypt(&identity, ciphertext, limits)
    })();
    bytes_outcome(scope, result)
}

#[op2]
fn op_vael_age_inspect<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    ciphertext: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let limits = AgeLimits::default();
        let ciphertext = checked_view(scope, ciphertext)?;
        if ciphertext.length > limits.max_ciphertext {
            return Err(AgeError::limit());
        }
        let ciphertext = copy_inspect_prefix(scope, &ciphertext)?;
        inspect(ciphertext, limits)
    })();
    inspection_outcome(scope, result)
}

deno_core::extension!(
    vaeljs_age,
    ops = [
        op_vael_age_generate_identity,
        op_vael_age_identity_to_recipient,
        op_vael_age_encrypt,
        op_vael_age_decrypt,
        op_vael_age_inspect
    ],
    docs = "Synchronous binary age v1 ops behind `Vael.getBuiltInModule(\"vael:age\")`."
);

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

    fn default_limits() -> AgeLimits {
        AgeLimits::default()
    }

    // X25519 test vector published in the age crate's own unit tests. It is a
    // public test key, never a credential, and must only be used for fixtures.
    const TEST_IDENTITY: &str =
        "AGE-SECRET-KEY-1GQ9778VQXMMJVE8SK7J6VT8UJ4HDQAJUVSFCWCM02D8GEWQ72PVQ2Y5J33";
    const TEST_RECIPIENT: &str = "age1t7rxyev2z3rw82stdlrrepyc39nvn86l5078zqkf5uasdy86jp6svpy7pa";

    #[test]
    fn test_identity_derives_the_published_recipient() {
        assert_eq!(
            identity_to_recipient(TEST_IDENTITY).unwrap(),
            TEST_RECIPIENT
        );
    }

    #[test]
    fn independent_age_cli_fixture_decrypts() {
        // Produced with the age 1.3.2 command-line tool:
        //   printf 'neo:age interop fixture' |
        //     age --encrypt --recipient <TEST_RECIPIENT>
        // The identity above is the matching public upstream test key.
        let ciphertext = decode_hex(
            "6167652d656e6372797074696f6e2e6f72672f76310a2d3e20583235353139203865565a39572b2b7346766b5a2b4f6f52764c3930367346785737726d2f57762b4a79762f4147377067410a30486632774b554d717734646b38466f3479773747354c4b6d67666c336f315a444145426b4a68764c50380a2d2d2d2066343976564d30694d696942456a454972686b6b5237394a72504d656f47744e7730725a305267782b6a730a299f3a639e16f5d4605db5bc12063db20d7dc0b76fce5a856ac3dbfe20e767ae66c874752e9da729e2e610bfd65ef16edcd38ce8f45dfa",
        );
        let plaintext = decrypt(TEST_IDENTITY, ciphertext, default_limits()).unwrap();
        assert_eq!(plaintext, b"neo:age interop fixture");
    }

    #[test]
    fn generated_identities_roundtrip_and_are_distinct() {
        let (first_identity, first_recipient) = generate_identity().unwrap();
        let (second_identity, second_recipient) = generate_identity().unwrap();
        assert_ne!(first_identity, second_identity);
        assert_ne!(first_recipient, second_recipient);
        assert_eq!(
            identity_to_recipient(&first_identity).unwrap(),
            first_recipient
        );
        assert!(first_identity.starts_with("AGE-SECRET-KEY-PQ-1"));
        assert!(first_recipient.starts_with("age1pq1"));
        let ciphertext = encrypt(&first_recipient, b"hello".to_vec(), default_limits()).unwrap();
        assert!(ciphertext.starts_with(BINARY_MAGIC));
        let inspection = inspect(ciphertext.clone(), default_limits()).unwrap();
        assert_eq!(inspection.post_quantum_status, "yes");
        assert!(inspection.is_post_quantum);
        assert_eq!(inspection.stanza_types, vec!["mlkem768x25519".to_owned()]);
        assert_eq!(inspection.stanza_count, 1);
        assert_eq!(
            decrypt(&first_identity, ciphertext, default_limits()).unwrap(),
            b"hello"
        );

        let (x_identity, x_recipient) =
            generate_identity_with_algorithm(AgeGenerateAlgorithm::X25519).unwrap();
        assert!(x_identity.starts_with("AGE-SECRET-KEY-1"));
        assert!(x_recipient.starts_with("age1"));
        assert!(!x_recipient.starts_with("age1pq1"));
        assert_eq!(identity_to_recipient(&x_identity).unwrap(), x_recipient);
        let x_ciphertext =
            encrypt(&x_recipient, b"hello-x25519".to_vec(), default_limits()).unwrap();
        let x_inspection = inspect(x_ciphertext.clone(), default_limits()).unwrap();
        assert_eq!(x_inspection.post_quantum_status, "no");
        assert!(!x_inspection.is_post_quantum);
        assert_eq!(x_inspection.stanza_types, vec!["X25519".to_owned()]);
        assert_eq!(x_inspection.stanza_count, 1);
        assert_eq!(
            decrypt(&x_identity, x_ciphertext, default_limits()).unwrap(),
            b"hello-x25519"
        );
    }

    #[test]
    fn roundtrips_empty_binary_unicode_and_large_payloads() {
        let (identity, recipient) = generate_identity().unwrap();
        let unicode = "Grüße, 世界, 🦀".as_bytes();
        let all_bytes: Vec<u8> = (0..=255u8).collect();
        let mut large = vec![0u8; 1024 * 1024 + 3];
        for (index, byte) in large.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        for plaintext in [&b""[..], unicode, &all_bytes, &large] {
            let ciphertext = encrypt(&recipient, plaintext.to_vec(), default_limits()).unwrap();
            assert!(ciphertext.starts_with(BINARY_MAGIC));
            assert_eq!(
                decrypt(&identity, ciphertext, default_limits()).unwrap(),
                plaintext
            );
        }
    }

    #[test]
    fn wrong_identity_is_reported_separately_from_format_errors() {
        let (identity, _recipient) = generate_identity().unwrap();
        let (_other_identity, other_recipient) = generate_identity().unwrap();
        let ciphertext = encrypt(&other_recipient, b"secret".to_vec(), default_limits()).unwrap();

        assert_eq!(
            decrypt(&identity, ciphertext.clone(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::IdentityMismatch
        );
        assert_eq!(
            decrypt(&identity, Vec::new(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Format
        );
        assert_eq!(
            decrypt(&identity, b"not an age file".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Format
        );
    }

    #[test]
    fn passphrase_encrypted_files_are_reported_as_unsupported() {
        let passphrase =
            neotales_age::AgeRecipient::from_passphrase_default("not a real passphrase").unwrap();
        let ciphertext = AgeFile::encrypt(b"secret", &[passphrase]).unwrap();
        assert!(ciphertext.starts_with(BINARY_MAGIC));
        assert_eq!(
            decrypt(TEST_IDENTITY, ciphertext, default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Format
        );
    }

    #[test]
    fn armor_is_reported_as_unsupported() {
        let (identity, recipient) = generate_identity().unwrap();
        let armored = AgeFile::encrypt_armored(
            b"secret",
            &[AgeRecipient::from_public_key(&recipient).unwrap()],
        )
        .unwrap();
        assert!(armored.starts_with("-----BEGIN AGE ENCRYPTED FILE-----"));
        assert_eq!(
            decrypt(&identity, armored.into_bytes(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Format
        );
    }

    #[test]
    fn every_single_bit_flip_is_rejected() {
        let (identity, recipient) = generate_identity().unwrap();
        let ciphertext = encrypt(&recipient, b"\x00\xffbinary".to_vec(), default_limits()).unwrap();
        for byte in 0..ciphertext.len() {
            for bit in 0..8 {
                let mut tampered = ciphertext.clone();
                tampered[byte] ^= 1 << bit;
                let result = decrypt(&identity, tampered, default_limits());
                assert!(result.is_err(), "byte {byte} bit {bit} was accepted");
                let code = result.unwrap_err().code();
                assert!(
                    matches!(
                        code,
                        AgeErrorCode::Authentication
                            | AgeErrorCode::Format
                            | AgeErrorCode::IdentityMismatch
                    ),
                    "unexpected code {code:?} for byte {byte} bit {bit}"
                );
            }
        }
    }

    #[test]
    fn truncation_is_rejected_at_every_prefix() {
        let (identity, recipient) = generate_identity().unwrap();
        let ciphertext = encrypt(
            &recipient,
            b"payload for truncation".to_vec(),
            default_limits(),
        )
        .unwrap();
        for length in 0..ciphertext.len() {
            let error = decrypt(&identity, ciphertext[..length].to_vec(), default_limits())
                .expect_err("a truncated file must fail");
            assert!(
                matches!(
                    error.code(),
                    AgeErrorCode::Format | AgeErrorCode::Authentication
                ),
                "prefix length {length} produced {:?}",
                error.code()
            );
        }
    }

    #[test]
    fn payload_tampering_is_an_authentication_failure() {
        let (identity, recipient) = generate_identity().unwrap();
        let mut ciphertext = encrypt(&recipient, b"payload".to_vec(), default_limits()).unwrap();
        let last = ciphertext.len() - 1;
        ciphertext[last] ^= 1;
        assert_eq!(
            decrypt(&identity, ciphertext, default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Authentication
        );
    }

    #[test]
    fn key_text_limit_is_checked_before_trimming() {
        let padding = |length: usize| " ".repeat(length);
        let identity = format!(
            "{}{}",
            padding(MAX_KEY_TEXT_BYTES - TEST_IDENTITY.len()),
            TEST_IDENTITY
        );
        assert_eq!(identity.len(), MAX_KEY_TEXT_BYTES);
        assert_eq!(identity_to_recipient(&identity).unwrap(), TEST_RECIPIENT);
        assert_eq!(
            identity_to_recipient(&format!(" {identity}"))
                .unwrap_err()
                .code(),
            AgeErrorCode::Identity
        );

        let recipient = format!(
            "{}{}",
            padding(MAX_KEY_TEXT_BYTES - TEST_RECIPIENT.len()),
            TEST_RECIPIENT
        );
        assert_eq!(recipient.len(), MAX_KEY_TEXT_BYTES);
        assert!(
            !encrypt(&recipient, b"x".to_vec(), default_limits())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            encrypt(&format!(" {recipient}"), b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Recipient
        );

        let huge = format!("{}{}{}", padding(10_000), TEST_IDENTITY, padding(10_000));
        assert_eq!(
            identity_to_recipient(&huge).unwrap_err().code(),
            AgeErrorCode::Identity
        );
        let huge_recipient = format!("{}{}", padding(10_000), TEST_RECIPIENT);
        assert_eq!(
            encrypt(&huge_recipient, b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Recipient
        );
    }

    #[test]
    fn invalid_and_unsupported_keys_are_rejected() {
        for bad in [
            "",
            "not-a-key",
            "age1notavalidrecipient",
            "AGE-SECRET-KEY-1AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            assert_eq!(
                identity_to_recipient(bad).unwrap_err().code(),
                AgeErrorCode::Identity
            );
            assert_eq!(
                encrypt(bad, b"x".to_vec(), default_limits())
                    .unwrap_err()
                    .code(),
                AgeErrorCode::Recipient
            );
        }
        assert_eq!(
            decrypt(TEST_RECIPIENT, b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Identity
        );

        // A valid post-quantum hybrid key pair is supported and roundtrips.
        let hybrid = AgeKey::generate_hybrid().unwrap();
        assert!(hybrid.public_key.len() <= MAX_KEY_TEXT_BYTES);
        assert_eq!(
            identity_to_recipient(&hybrid.private_key).unwrap(),
            hybrid.public_key
        );
        let hybrid_ct = encrypt(&hybrid.public_key, b"pq".to_vec(), default_limits()).unwrap();
        assert_eq!(
            decrypt(&hybrid.private_key, hybrid_ct, default_limits()).unwrap(),
            b"pq"
        );

        // Other valid age recipient kinds (e.g. tagged P-256) remain unsupported.
        const TAGGED_RECIPIENT: &str =
            "age1tag1qt8lw0ual6avlwmwatk888yqnmdamm7xfd0wak53ut6elz5c4swx2yqdj4e";
        assert_eq!(
            encrypt(TAGGED_RECIPIENT, b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Unsupported
        );
        assert_eq!(
            encrypt("age1foo!@#", b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Recipient,
            "malformed age-prefixed text is invalid, not unsupported"
        );
    }

    #[test]
    fn low_order_x25519_recipient_is_a_recipient_error() {
        // Bech32 for the all-zero X25519 public key. A low-order point makes
        // the X25519 shared secret all zero; the backend reports that as a
        // `Crypto` message, which must be classified as bad recipient input,
        // not as an internal failure.
        const LOW_ORDER_RECIPIENT: &str =
            "age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq5cu47z";
        #[allow(deprecated)]
        let low_order_encoded = AgeRecipient::from_x25519_bytes([0u8; 32])
            .to_public_key()
            .unwrap();
        assert_eq!(low_order_encoded, LOW_ORDER_RECIPIENT);
        assert_eq!(
            encrypt(LOW_ORDER_RECIPIENT, b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Recipient
        );
        // The mapping is narrow: an unrelated primitive failure is not a bad
        // recipient and must not be reclassified.
        assert_eq!(
            map_encrypt_error(AgeCrateError::Crypto("ChaCha20-Poly1305 encryption")).code(),
            AgeErrorCode::Internal
        );
    }

    #[test]
    fn low_order_hybrid_recipient_is_rejected() {
        let hybrid = AgeKey::generate_hybrid().unwrap();
        let recipient = AgeRecipient::from_public_key(&hybrid.public_key).unwrap();
        let mut bytes = recipient.hybrid_public_key_bytes().unwrap();
        assert_eq!(bytes.len(), 1216);
        bytes[1184..1216].fill(0);
        let crafted = AgeRecipient::from_hybrid_public_key_bytes(&bytes)
            .unwrap()
            .to_public_key()
            .unwrap();
        assert_eq!(
            encrypt(&crafted, b"x".to_vec(), default_limits())
                .unwrap_err()
                .code(),
            AgeErrorCode::Recipient
        );
    }

    #[test]
    fn low_order_hybrid_stanza_fails_closed_for_the_whole_file() {
        // One low-order hybrid stanza plus a well-formed X25519 stanza. The
        // pre-screen rejects the file before stanza selection, even though a
        // backend that skipped the low-order stanza could continue.
        let mut enc = vec![0x11u8; 1120];
        enc[1088..1120].fill(0);
        let encoded = STANDARD_NO_PAD.encode(enc);
        let mut header = Vec::new();
        header.extend_from_slice(b"age-encryption.org/v1\n");
        header.extend_from_slice(b"-> mlkem768x25519 ");
        header.extend_from_slice(encoded.as_bytes());
        header.extend_from_slice(b"\n");
        header.extend_from_slice(
            b"-> X25519 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\nYWFh\n--- AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n",
        );
        let error = decrypt(TEST_IDENTITY, header, default_limits()).unwrap_err();
        assert_eq!(error.code(), AgeErrorCode::Format);
    }

    #[test]
    fn recognized_unsupported_identities_are_unsupported() {
        assert_eq!(
            identity_to_recipient("-----BEGIN OPENSSH PRIVATE KEY-----\n")
                .unwrap_err()
                .code(),
            AgeErrorCode::Unsupported
        );
        assert_eq!(
            identity_to_recipient(
                "AGE-SECRET-KEY-SSH-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ"
            )
            .unwrap_err()
            .code(),
            AgeErrorCode::Unsupported
        );
        assert_eq!(
            identity_to_recipient("not-an-identity").unwrap_err().code(),
            AgeErrorCode::Identity
        );
    }

    #[test]
    fn low_order_x25519_shares_are_detected() {
        // The seven canonical little-endian low-order points (bit 255 clear),
        // independently transcribed from <https://cr.yp.to/ecdh.html>. Every
        // X25519 scalar times one of these is the all-zero output; verified
        // against the RFC 7748 ladder and matching
        // `curve25519_dalek::constants::X25519_LOW_ORDER_POINTS`.
        let points: [[u8; 32]; 7] = [
            // 0
            [0x00; 32],
            // 1
            [
                0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x00,
            ],
            // 325606250916557431795983626356110631294008115727848805560023387167927233504
            [
                0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f,
                0xc4, 0x6a, 0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16,
                0x5f, 0x49, 0xb8, 0x00,
            ],
            // 39382357235489614581723060781553021112529911719440698176882885853963445705823
            [
                0x5f, 0x9c, 0x95, 0xbc, 0xa3, 0x50, 0x8c, 0x24, 0xb1, 0xd0, 0xb1, 0x55, 0x9c, 0x83,
                0xef, 0x5b, 0x04, 0x44, 0x5c, 0xc4, 0x58, 0x1c, 0x8e, 0x86, 0xd8, 0x22, 0x4e, 0xdd,
                0xd0, 0x9f, 0x11, 0x57,
            ],
            // p - 1
            [
                0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0x7f,
            ],
            // p
            [
                0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0x7f,
            ],
            // p + 1
            [
                0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                0xff, 0xff, 0xff, 0x7f,
            ],
        ];
        for point in points {
            assert!(
                is_low_order_x25519_share(&point),
                "missed low-order point {point:02x?}"
            );
            // X25519 ignores bit 255, so the same point with the top bit set
            // must be recognized too.
            let mut high_bit = point;
            high_bit[31] |= 0x80;
            assert!(
                is_low_order_x25519_share(&high_bit),
                "missed high-bit low-order point {high_bit:02x?}"
            );
        }

        // The `hybrid` CCTV vector's share is an ordinary point; it must not be
        // mistaken for a low-order one.
        let ordinary =
            decode_hex("4c4885d32a6aafe6e9bdca973720952692fb3aec0f755c0f2fb29011b1433827");
        let mut share = [0u8; 32];
        share.copy_from_slice(&ordinary);
        assert!(!is_low_order_x25519_share(&share));
        let mut two = [0u8; 32];
        two[0] = 0x02;
        assert!(!is_low_order_x25519_share(&two));
    }

    #[test]
    fn low_order_hybrid_share_is_a_header_failure() {
        let low_order_enc = vec![0u8; 1120]; // trailing X25519 share is 0
        let mut header = Vec::new();
        header.extend_from_slice(BINARY_MAGIC);
        header.extend_from_slice(b"-> mlkem768x25519 ");
        header.extend_from_slice(STANDARD_NO_PAD.encode(&low_order_enc).as_bytes());
        header.extend_from_slice(b"\n--- 0000\n");
        assert!(header_has_low_order_mlkem768x25519_share(&header).unwrap());

        // A normal share in the same position is not rejected.
        let mut ordinary_enc = vec![0u8; 1120];
        ordinary_enc[1088..].copy_from_slice(&decode_hex(
            "4c4885d32a6aafe6e9bdca973720952692fb3aec0f755c0f2fb29011b1433827",
        ));
        let mut ordinary_header = Vec::new();
        ordinary_header.extend_from_slice(BINARY_MAGIC);
        ordinary_header.extend_from_slice(b"-> mlkem768x25519 ");
        ordinary_header.extend_from_slice(STANDARD_NO_PAD.encode(&ordinary_enc).as_bytes());
        ordinary_header.extend_from_slice(b"\n--- 0000\n");
        assert!(!header_has_low_order_mlkem768x25519_share(&ordinary_header).unwrap());

        // The payload after the `---` line is not header, even if it contains a
        // stanza-shaped line with a low-order share.
        let mut payload_trap = ordinary_header.clone();
        payload_trap.extend_from_slice(b"-> mlkem768x25519 ");
        payload_trap.extend_from_slice(STANDARD_NO_PAD.encode(&low_order_enc).as_bytes());
        payload_trap.push(b'\n');
        assert!(!header_has_low_order_mlkem768x25519_share(&payload_trap).unwrap());

        // A stanza whose `enc` is not 1120 bytes is left to the backend.
        let mut short_header = Vec::new();
        short_header.extend_from_slice(BINARY_MAGIC);
        short_header.extend_from_slice(b"-> mlkem768x25519 ");
        short_header.extend_from_slice(STANDARD_NO_PAD.encode([0u8; 1088]).as_bytes());
        short_header.extend_from_slice(b"\n--- 0000\n");
        assert!(!header_has_low_order_mlkem768x25519_share(&short_header).unwrap());
    }

    #[test]
    fn small_limits_are_checked_at_the_boundary() {
        let (identity, recipient) = generate_identity().unwrap();
        let limits = AgeLimits {
            max_plaintext: 16,
            max_ciphertext: 4096,
        };

        let ciphertext = encrypt(&recipient, vec![0u8; 16], limits).unwrap();
        assert!(decrypt(&identity, ciphertext.clone(), limits).is_ok());
        assert_eq!(
            encrypt(&recipient, vec![0u8; 17], limits)
                .unwrap_err()
                .code(),
            AgeErrorCode::Limit
        );
        assert_eq!(
            decrypt(
                &identity,
                ciphertext.clone(),
                AgeLimits {
                    max_plaintext: 16,
                    max_ciphertext: ciphertext.len() - 1,
                }
            )
            .unwrap_err()
            .code(),
            AgeErrorCode::Limit
        );
        assert_eq!(
            decrypt(
                &identity,
                ciphertext,
                AgeLimits {
                    max_plaintext: 15,
                    max_ciphertext: 4096,
                }
            )
            .unwrap_err()
            .code(),
            AgeErrorCode::Limit
        );
    }

    #[test]
    fn ciphertext_limit_is_enforced_before_parsing() {
        let (identity, _recipient) = generate_identity().unwrap();
        assert_eq!(
            decrypt(
                &identity,
                vec![0u8; 4],
                AgeLimits {
                    max_plaintext: 0,
                    max_ciphertext: 3,
                }
            )
            .unwrap_err()
            .code(),
            AgeErrorCode::Limit
        );
    }

    #[test]
    fn bounded_writer_refuses_growth_after_the_limit() {
        let mut writer = BoundedVec::try_with_capacity(3, 3).unwrap();
        writer.write_all(b"abc").unwrap();
        assert!(writer.write(b"d").is_err());
        assert_eq!(writer.try_into_inner().unwrap(), b"abc");
    }

    #[test]
    fn errors_have_stable_codes_and_no_input_bytes() {
        for (code, expected) in [
            (AgeErrorCode::Identity, "VAEL_AGE_IDENTITY"),
            (AgeErrorCode::Recipient, "VAEL_AGE_RECIPIENT"),
            (AgeErrorCode::Unsupported, "VAEL_AGE_UNSUPPORTED"),
            (AgeErrorCode::Format, "VAEL_AGE_FORMAT"),
            (AgeErrorCode::IdentityMismatch, "VAEL_AGE_IDENTITY_MISMATCH"),
            (AgeErrorCode::Authentication, "VAEL_AGE_AUTH"),
            (AgeErrorCode::Detached, "VAEL_AGE_DETACHED"),
            (AgeErrorCode::Limit, "VAEL_AGE_LIMIT"),
            (AgeErrorCode::Random, "VAEL_AGE_RANDOM"),
            (AgeErrorCode::Internal, "VAEL_AGE_INTERNAL"),
        ] {
            let error = AgeError::new(code);
            assert_eq!(error.code().as_str(), Some(expected));
            assert_eq!(error.code().js_class(), "Error");
            assert!(!error.message().is_empty());
            assert!(!error.message().contains('\u{0}'));
        }
        assert_eq!(AgeError::new(AgeErrorCode::Type).code().as_str(), None);
        assert_eq!(
            AgeError::new(AgeErrorCode::Type).code().js_class(),
            "TypeError"
        );
    }

    #[test]
    fn backend_errors_map_to_stable_codes() {
        assert_eq!(
            map_random_error(AgeCrateError::Random).code(),
            AgeErrorCode::Random
        );
        assert_eq!(
            map_encrypt_error(AgeCrateError::Random).code(),
            AgeErrorCode::Random
        );
        assert_eq!(
            map_encrypt_error(AgeCrateError::Io(io::Error::other("limit"))).code(),
            AgeErrorCode::Limit
        );
        assert_eq!(
            map_decrypt_error(&AgeCrateError::NoMatchingIdentity).code(),
            AgeErrorCode::IdentityMismatch
        );
        assert_eq!(
            map_decrypt_error(&AgeCrateError::InvalidMac).code(),
            AgeErrorCode::Authentication
        );
        assert_eq!(
            map_decrypt_error(&AgeCrateError::AuthenticationFailed).code(),
            AgeErrorCode::Authentication
        );
        assert_eq!(
            map_decrypt_error(&AgeCrateError::Truncated).code(),
            AgeErrorCode::Format
        );
        assert_eq!(
            map_decrypt_error(&AgeCrateError::LimitExceeded("payload")).code(),
            AgeErrorCode::Limit
        );
    }

    #[test]
    fn default_limits_match_the_documented_constants() {
        let limits = AgeLimits::default();
        assert_eq!(limits.max_plaintext, MAX_PLAINTEXT_BYTES);
        assert_eq!(limits.max_ciphertext, MAX_CIPHERTEXT_BYTES);
    }

    #[test]
    fn fixture_hex_helpers_roundtrip() {
        assert_eq!(encode_hex(&decode_hex("00ff10")), "00ff10");
    }
}
