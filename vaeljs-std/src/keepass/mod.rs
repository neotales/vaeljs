//! Engine-neutral synchronous KeePass KDBX core for `vael:keepass`.
//!
//! The document model, credential assembly, read-budget profiles, error
//! mapping, path/uuid/OTP/merge/recycle/history handling, binary-pool
//! compaction, and byte `open`/`save` live here. It has no JavaScript engine,
//! no `tokio`, and no filesystem policy beyond the shared native file helpers.
//!
//! # Security contract
//!
//! * Passwords, protected fields, OTP seeds, and key-file bytes are never
//!   snapshot fields. They cross the boundary only through an explicit reveal.
//! * A new document saves with `KdbxWriteOptions::recommended()`: KDBX 4.1,
//!   Argon2id, AES-256-CBC, GZip. The crate's `save_default` is never called.
//! * An opened document preserves its captured writer settings unless the
//!   caller passes an explicit preset.
//! * The default read budget is tighter than `KdbxReadLimits::default()`; a
//!   caller may only lower it.
//! * Locally created ids come from `getrandom` through `uuid::random`, and
//!   an entropy failure there is `VAEL_KEEPASS_RANDOM` instead of a panic.
//!   In neotales-keepass 0.1 `Entry::new` is the only public entry
//!   constructor, so it is called and its id immediately replaced with a
//!   locally drawn one. Note `Entry::new` itself first calls
//!   `KdbxUuid::new_random()`, which can still panic on OS entropy failure
//!   before the locally drawn replacement happens.
//! * A removed attachment is compacted out of the single `binary_pool`
//!   (0.1 keeps one pool across KDBX 3/4, with no legacy fallback vector),
//!   so deleted bytes cannot reappear on save.
//! * Vaults are zeroized on drop, including the off-thread save snapshot.

mod credentials;
mod database;
mod error;
#[cfg(not(target_arch = "wasm32"))]
pub mod file;
pub mod json;
mod limits;
mod otp;
mod uuid;

pub use credentials::{
    CredentialInput, HandleEntry, OpenInProgressGuard, PendingSource, build_credentials,
    resolve_key_file_once,
};
pub use database::{
    AttachmentInfo, DatabaseMeta, DeleteMode, DeleteOptions, EntryInfo, EntryInput, EntryPatch,
    FieldInfo, FieldInput, FindResult, GroupInfo, GroupInput, KeePassTimesInfo, ListOptions,
    MergeStrategyOption, PathComparison, PlainField, ProtectedField, SaveOptions, SaveOverrides,
    SavePreset, SaveResult, SearchHit, Vault,
};
pub use error::{
    KeePassError, KeePassErrorCode, KeePassIoReason, KeePassLimitDetail, KeePassLimitParameter,
};
pub use limits::{
    KeePassLimits, KeePassLimitsProfile, Limits, MAX_KEY_FILE_BYTES, MAX_PATH_BYTES,
    MAX_QUERY_CHARS, MAX_SECRET_BYTES, MAX_SHORT_TEXT_BYTES,
};
pub use otp::{
    HotpParams, OtpAlgorithmOption, OtpConfig, OtpDigitsOption, OtpEncoderOption, SecretInput,
    TotpParams, encode_base32, hotp, parse_otp_uri, totp, verify_hotp, verify_totp,
};
pub use uuid::{format as format_uuid, parse as parse_uuid, random as random_uuid};

use neotales_keepass::{OtpAlgorithm, OtpDigits, OtpEncoder, OtpKind, OtpUri, OtpUriParams};

/// Shared JavaScript facade for `vael:keepass`.
///
/// V8 (`vaeljs-core`) and QuickJS (`vaeljs-lite-core`) both embed this source.
/// It lives in this crate so each binding reads [`JS_FACADE`] instead of a
/// cross-crate `include_str!`. A relative include that leaves the publishing
/// crate's root is not in the `.crate` tarball, and `cargo package`
/// verification fails with `couldn't read`.
///
/// The text is the `createVaelKeepass` function declaration. Bindings
/// parenthesize it (`(\n` … `\n)`) before evaluating it as an expression.
pub const JS_FACADE: &str = include_str!("facade.js");

/// The canonical `vael:keepass` import specifier and module registry key.
pub const SPECIFIER: &str = "vael:keepass";

/// The named exports of the `vael:keepass` JavaScript module, in property order.
pub const EXPORTS: &[&str] = &[
    "KeePassError",
    "create",
    "open",
    "openSync",
    "openFile",
    "openFileSync",
    "parseOtpUri",
    "totp",
    "hotp",
    "verifyTotp",
    "verifyHotp",
    "Database",
];

/// The `database::otp_uri_params` re-export used by both engine bindings.
pub use database::{otp_uri_params, parse_otp};

/// Re-exported OTP enum aliases for the bindings.
pub type CrateOtpAlgorithm = OtpAlgorithm;
/// Re-exported OTP digit enum alias for the bindings.
pub type CrateOtpDigits = OtpDigits;
/// Re-exported OTP encoder enum alias for the bindings.
pub type CrateOtpEncoder = OtpEncoder;
/// Re-exported OTP kind enum alias for the bindings.
pub type CrateOtpKind = OtpKind;
/// Re-exported parsed OTP URI type for the bindings.
pub type CrateOtpUri = OtpUri;
/// Re-exported OTP URI parameter type for the bindings.
pub type CrateOtpUriParams<'a> = OtpUriParams<'a>;
/// Re-exported outer cipher enum alias for the bindings.
pub type CrateOuterCipher = neotales_keepass::KdbxOuterCipher;
/// Re-exported KDF enum alias for the bindings.
pub type CrateKdf = neotales_keepass::KdbxKdf;
/// Re-exported compression enum alias for the bindings.
pub type CrateCompression = neotales_keepass::KdbxCompression;
/// Re-exported writer-options alias for the bindings (`SaveResult`).
pub type CrateWriteOptions = neotales_keepass::KdbxWriteOptions;
