//! Stable `vael:keepass` error taxonomy.
//!
//! Errors never carry passwords, key-file bytes, protected field values, OTP
//! URIs, or filesystem paths. Diagnostic text is either fixed here or is the
//! crate's own documented non-secret message.

use neotales_keepass::{
    KdbxError, KdbxFailureKind, KdbxLimitDetail, KdbxLimitParameter, MemoryProtectionError,
    PathError,
};

/// Stable machine-readable failure category exposed as `error.code`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeePassErrorCode {
    /// Input ended before a declared value.
    Truncated,
    /// Input was structurally invalid.
    Malformed,
    /// A recognized feature is not implemented by this module.
    Unsupported,
    /// A caller-selected resource limit was exceeded.
    Limit,
    /// Authentication or integrity verification failed.
    Auth,
    /// A model, path, or option argument was invalid.
    Invalid,
    /// The underlying stream failed.
    Io,
    /// The crate reported cooperative cancellation.
    Cancelled,
    /// The handle was closed.
    Closed,
    /// A requested node, field, attachment, or OTP was absent.
    NotFound,
    /// The document cannot be saved without silent data loss.
    Lossy,
    /// A group move would create a cycle.
    Cycle,
    /// A path is a symlink.
    UnsafePath,
    /// The operating system entropy source failed.
    Random,
    /// A mutex was poisoned, a worker panicked, or a message was refused.
    Internal,
    /// The runtime permission policy denied a host-file operation in
    /// checked (non-fast-path) mode.
    PermissionDenied,
}

impl KeePassErrorCode {
    /// The `error.code` string for this failure.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Truncated => "VAEL_KEEPASS_TRUNCATED",
            Self::Malformed => "VAEL_KEEPASS_MALFORMED",
            Self::Unsupported => "VAEL_KEEPASS_UNSUPPORTED",
            Self::Limit => "VAEL_KEEPASS_LIMIT",
            Self::Auth => "VAEL_KEEPASS_AUTH",
            Self::Invalid => "VAEL_KEEPASS_INVALID",
            Self::Io => "VAEL_KEEPASS_IO",
            Self::Cancelled => "VAEL_KEEPASS_CANCELLED",
            Self::Closed => "VAEL_KEEPASS_CLOSED",
            Self::NotFound => "VAEL_KEEPASS_NOT_FOUND",
            Self::Lossy => "VAEL_KEEPASS_LOSSY",
            Self::Cycle => "VAEL_KEEPASS_CYCLE",
            Self::UnsafePath => "VAEL_KEEPASS_UNSAFE_PATH",
            Self::Random => "VAEL_KEEPASS_RANDOM",
            Self::Internal => "VAEL_KEEPASS_INTERNAL",
            Self::PermissionDenied => "VAEL_PERMISSION_DENIED",
        }
    }
}

/// The Argon2 parameter that exceeded a handle's read budget.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeePassLimitParameter {
    /// Total Argon2 memory in kibibytes.
    Argon2Memory,
    /// Argon2 pass count.
    Argon2Time,
    /// Argon2 lane count.
    Argon2Lanes,
    /// Total memory multiplied by passes.
    Argon2Work,
}

impl KeePassLimitParameter {
    /// The JavaScript `error.limit.parameter` value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Argon2Memory => "argon2Memory",
            Self::Argon2Time => "argon2Time",
            Self::Argon2Lanes => "argon2Lanes",
            Self::Argon2Work => "argon2Work",
        }
    }
}

/// Numeric details for an Argon2 resource-limit failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeePassLimitDetail {
    /// Parameter that failed.
    pub parameter: KeePassLimitParameter,
    /// Requested value, or `None` when it is above `Number.MAX_SAFE_INTEGER`.
    pub actual: Option<u64>,
    /// Configured ceiling.
    pub maximum: u64,
}

/// Filesystem failure reason exposed as `error.reason`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeePassIoReason {
    /// The file does not exist.
    NotFound,
    /// Permission was denied.
    Permission,
    /// The path names a directory.
    IsDirectory,
    /// Any other I/O failure.
    ///
    /// Symlink refusals use `VAEL_KEEPASS_UNSAFE_PATH`, not an I/O reason.
    Io,
}

impl KeePassIoReason {
    /// The JavaScript `error.reason` value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not-found",
            Self::Permission => "permission",
            Self::IsDirectory => "is-directory",
            Self::Io => "io",
        }
    }
}

/// A `vael:keepass` operational failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeePassError {
    code: KeePassErrorCode,
    message: String,
    limit: Option<KeePassLimitDetail>,
    reason: Option<KeePassIoReason>,
}

/// Largest integer a JavaScript number can represent exactly.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

impl KeePassError {
    /// Creates an error with a fixed message.
    #[must_use]
    pub fn new(code: KeePassErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            limit: None,
            reason: None,
        }
    }

    /// Creates an error with the fixed message for `code`.
    #[must_use]
    pub fn fixed(code: KeePassErrorCode) -> Self {
        Self::new(code, fixed_message(code))
    }

    /// Returns the stable failure category.
    #[must_use]
    pub const fn code(&self) -> KeePassErrorCode {
        self.code
    }

    /// Returns the safe diagnostic message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns Argon2 limit details when present.
    #[must_use]
    pub const fn limit(&self) -> Option<KeePassLimitDetail> {
        self.limit
    }

    /// Returns a filesystem reason when present.
    #[must_use]
    pub const fn reason(&self) -> Option<KeePassIoReason> {
        self.reason
    }

    /// Attaches a filesystem reason.
    #[must_use]
    pub fn with_reason(mut self, reason: KeePassIoReason) -> Self {
        self.reason = Some(reason);
        self
    }

    /// Maps a crate error to the public taxonomy.
    #[must_use]
    pub fn from_kdbx(error: KdbxError) -> Self {
        let message = error.message.as_str();
        let mut mapped = match error.kind {
            KdbxFailureKind::Truncated => {
                Self::new(KeePassErrorCode::Truncated, "KDBX input ended unexpectedly")
            }
            KdbxFailureKind::Malformed => {
                Self::new(KeePassErrorCode::Malformed, error.message.clone())
            }
            KdbxFailureKind::Unsupported if message == "document cannot be saved losslessly" => {
                Self::fixed(KeePassErrorCode::Lossy)
            }
            KdbxFailureKind::Unsupported => {
                Self::new(KeePassErrorCode::Unsupported, error.message.clone())
            }
            KdbxFailureKind::ResourceLimit => {
                Self::new(KeePassErrorCode::Limit, error.message.clone())
            }
            KdbxFailureKind::Authentication
                if message == "operating-system entropy is unavailable" =>
            {
                Self::fixed(KeePassErrorCode::Random)
            }
            KdbxFailureKind::Authentication => Self::fixed(KeePassErrorCode::Auth),
            KdbxFailureKind::InvalidArgument => {
                Self::new(KeePassErrorCode::Invalid, error.message.clone())
            }
            KdbxFailureKind::Io => Self::new(KeePassErrorCode::Io, "KDBX stream I/O failed"),
            KdbxFailureKind::Cancelled => Self::fixed(KeePassErrorCode::Cancelled),
            _ => Self::internal(),
        };
        if let Some(detail) = error.limit_detail() {
            mapped.limit = Some(map_limit_detail(detail));
        }
        mapped
    }

    /// Maps an in-memory protection failure seen before the crate wraps it.
    #[must_use]
    pub fn from_memory_protection(error: MemoryProtectionError) -> Self {
        match error {
            MemoryProtectionError::EntropyUnavailable => Self::fixed(KeePassErrorCode::Random),
            MemoryProtectionError::ProtectFailed
            | MemoryProtectionError::UnprotectFailed
            | MemoryProtectionError::InvalidPlaintextLength
            | MemoryProtectionError::PinningFailed => Self::fixed(KeePassErrorCode::Auth),
            MemoryProtectionError::PlatformUnavailable
            | MemoryProtectionError::PinningUnavailable => {
                Self::fixed(KeePassErrorCode::Unsupported)
            }
            _ => Self::internal(),
        }
    }

    /// Maps a path query failure to `VAEL_KEEPASS_INVALID` with a fixed message.
    ///
    /// The segment is not echoed because group names can be sensitive.
    #[must_use]
    pub fn from_path(_error: PathError) -> Self {
        Self::new(KeePassErrorCode::Invalid, "invalid KDBX path")
    }

    /// Creates the fixed missing-node error.
    #[must_use]
    pub fn not_found() -> Self {
        Self::new(KeePassErrorCode::NotFound, "KDBX object was not found")
    }

    /// Creates the fixed closed-handle error.
    #[must_use]
    pub fn closed() -> Self {
        Self::new(KeePassErrorCode::Closed, "KDBX database is closed")
    }

    /// Creates the fixed not-open (pending) error.
    ///
    /// `VAEL_KEEPASS_INVALID` (not `VAEL_KEEPASS_CLOSED`) distinguishes a
    /// pending `new Database(path, credentials)` handle that was never opened
    /// from a handle that was opened and then closed.
    #[must_use]
    pub fn not_open() -> Self {
        Self::new(
            KeePassErrorCode::Invalid,
            "KDBX database is not open; call open() or openSync() first",
        )
    }

    /// Creates the fixed internal error.
    #[must_use]
    pub fn internal() -> Self {
        Self::new(KeePassErrorCode::Internal, "KDBX operation failed")
    }

    /// Creates the fixed cycle error.
    #[must_use]
    pub fn cycle() -> Self {
        Self::new(
            KeePassErrorCode::Cycle,
            "KDBX group move would create a cycle",
        )
    }

    /// Creates the fixed unsafe-path error.
    #[must_use]
    pub fn unsafe_path() -> Self {
        Self::new(KeePassErrorCode::UnsafePath, "KDBX path is a symlink")
    }

    /// Creates the fixed permission-denied error used when a host-file
    /// vault operation is refused in checked permission mode.
    #[must_use]
    pub fn permission_denied() -> Self {
        Self::fixed(KeePassErrorCode::PermissionDenied)
    }
}

impl std::fmt::Display for KeePassError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for KeePassError {}

fn map_limit_detail(detail: &KdbxLimitDetail) -> KeePassLimitDetail {
    KeePassLimitDetail {
        parameter: match detail.parameter {
            KdbxLimitParameter::Argon2Memory => KeePassLimitParameter::Argon2Memory,
            KdbxLimitParameter::Argon2Time => KeePassLimitParameter::Argon2Time,
            KdbxLimitParameter::Argon2Lanes => KeePassLimitParameter::Argon2Lanes,
            KdbxLimitParameter::Argon2Work => KeePassLimitParameter::Argon2Work,
        },
        actual: (detail.actual <= MAX_SAFE_INTEGER).then_some(detail.actual),
        maximum: detail.maximum,
    }
}

fn fixed_message(code: KeePassErrorCode) -> &'static str {
    match code {
        KeePassErrorCode::Truncated => "KDBX input ended unexpectedly",
        KeePassErrorCode::Malformed => "KDBX input is malformed",
        KeePassErrorCode::Unsupported => "KDBX feature is not supported",
        KeePassErrorCode::Limit => "KDBX resource limit was exceeded",
        KeePassErrorCode::Auth => "KDBX authentication failed",
        KeePassErrorCode::Invalid => "invalid KDBX argument",
        KeePassErrorCode::Io => "KDBX stream I/O failed",
        KeePassErrorCode::Cancelled => "KDBX operation cancelled",
        KeePassErrorCode::Closed => "KDBX database is closed",
        KeePassErrorCode::NotFound => "KDBX object was not found",
        KeePassErrorCode::Lossy => "document cannot be saved losslessly",
        KeePassErrorCode::Cycle => "KDBX group move would create a cycle",
        KeePassErrorCode::UnsafePath => "KDBX path is a symlink",
        KeePassErrorCode::Random => "operating system random number generator failed",
        KeePassErrorCode::Internal => "KDBX operation failed",
        KeePassErrorCode::PermissionDenied => {
            "Permission denied: vael:keepass host-file operations are not mediated in checked mode"
        }
    }
}
