//! Engine-neutral POSIX mode, ACL, extended attribute (`xattr`), and Windows
//! DACL primitives backing `vael:fs/acl`.
//!
//! # Platform capability model
//!
//! Capabilities are reported explicitly by [`capabilities`]:
//!
//! * **Linux**: `posix_mode: true`, `posix_acl: true` (via
//!   `system.posix_acl_access`), `xattr: true`, `windows_dacl: false`.
//! * **macOS**: `posix_mode: true`, `posix_acl: false`, `xattr: true`,
//!   `windows_dacl: false`.
//! * **Windows**: `posix_mode: false`, `posix_acl: false`, `xattr: false`,
//!   `windows_dacl: true`.
//!
//! Unsupported operations (for example `xattr` on Windows, Windows DACLs on
//! Unix, deny ACEs on POSIX, or `xattr` on a filesystem returning
//! `ENOTSUP`/`EOPNOTSUPP`) fail explicitly with [`AclErrorCode::Unsupported`]
//! rather than faking success.

mod error;
mod posix_acl;
#[cfg(windows)]
mod windows;
mod xattr;

use std::borrow::Cow;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};

pub use error::{AclError, AclErrorCode};
pub use posix_acl::{encode_posix_acl_xattr, parse_posix_acl_xattr};
pub use xattr::{MAX_XATTR_SIZE, get_xattr, list_xattrs, remove_xattr, set_xattr};

use error::map_io_error;

/// The canonical `vael:fs/acl` import specifier and module registry key.
pub const SPECIFIER: &str = "vael:fs/acl";

/// The named exports of the `vael:fs/acl` JavaScript module, in property order.
pub const EXPORTS: &[&str] = &[
    "capabilities",
    "getMode",
    "setMode",
    "getAcl",
    "setAcl",
    "listXattrs",
    "getXattr",
    "setXattr",
    "removeXattr",
];

/// Compile-target platform capabilities for `vael:fs/acl`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AclCapabilities {
    /// Operating system identifier (`std::env::consts::OS`).
    pub platform: &'static str,
    /// Whether POSIX `mode` permission bits (`0o7777`) are supported natively.
    pub posix_mode: bool,
    /// Whether extended POSIX.1e ACLs (`system.posix_acl_access`) are supported.
    pub posix_acl: bool,
    /// Whether extended attributes (`listxattr`/`getxattr`/`setxattr`/`removexattr`) are supported.
    pub xattr: bool,
    /// Whether Windows DACLs (`GetNamedSecurityInfoW`/`SetNamedSecurityInfoW`) are supported.
    pub windows_dacl: bool,
}

/// Returns the compile-target [`AclCapabilities`] for the current platform.
#[must_use]
pub const fn capabilities() -> AclCapabilities {
    AclCapabilities {
        platform: std::env::consts::OS,
        posix_mode: cfg!(unix),
        posix_acl: cfg!(target_os = "linux"),
        xattr: cfg!(any(target_os = "linux", target_os = "macos")),
        windows_dacl: cfg!(windows),
    }
}

/// Snapshot file mode and ownership metadata returned by [`get_mode`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModeInfo {
    /// Full raw OS mode word (`st_mode` on Unix, synthesized basic mask on Windows).
    pub mode: u32,
    /// Permission and special mode bits masked to `0o7777`.
    pub permissions: u32,
    /// Numeric owning user ID (`uid`) on Unix, or `None` on non-Unix platforms.
    pub owner: Option<u32>,
    /// Numeric owning group ID (`gid`) on Unix, or `None` on non-Unix platforms.
    pub group: Option<u32>,
    /// Whether the filesystem entry is marked read-only.
    pub readonly: bool,
}

/// ACL scheme used to interpret [`AclInfo`] and [`SetAclOptions`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum AclScheme {
    /// POSIX mode bits and optional Linux `system.posix_acl_access` entries.
    Posix,
    /// Windows Discretionary Access Control List (DACL) ACEs.
    Windows,
}

impl AclScheme {
    /// Returns the lowercase string name of the scheme (`"posix"` or `"windows"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Posix => "posix",
            Self::Windows => "windows",
        }
    }
}

/// Parsed ACL principal identifier.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum AclPrincipal {
    /// POSIX file owner (`"owner"`).
    Owner,
    /// POSIX owning group (`"group"`).
    Group,
    /// POSIX other/world (`"other"`).
    Other,
    /// POSIX.1e ACL mask (`"mask"`).
    Mask,
    /// Named numeric POSIX user (`"user:<uid>"`).
    User(u32),
    /// Named numeric POSIX group (`"group:<gid>"`).
    NamedGroup(u32),
    /// Windows Security Identifier string (e.g., `"S-1-5-18"`).
    Sid(String),
}

impl AclPrincipal {
    /// Parses a POSIX ACL principal string (`"owner"`, `"group"`, `"other"`,
    /// `"mask"`, `"user:<uid>"`, or `"group:<gid>"`).
    pub fn parse_posix(principal: &str) -> Result<Self, AclError> {
        match principal {
            "owner" => Ok(Self::Owner),
            "group" => Ok(Self::Group),
            "other" => Ok(Self::Other),
            "mask" => Ok(Self::Mask),
            _ => {
                if let Some(uid_str) = principal.strip_prefix("user:") {
                    if uid_str.is_empty() || !uid_str.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(AclError::invalid_argument(
                            "POSIX user principal must be 'user:<uid>' with a numeric uid",
                        ));
                    }
                    let uid = uid_str
                        .parse::<u32>()
                        .map_err(|_| AclError::invalid_argument("POSIX user uid overflows u32"))?;
                    if uid == u32::MAX {
                        return Err(AclError::invalid_argument(
                            "POSIX user id must not be ACL_UNDEFINED_ID",
                        ));
                    }
                    Ok(Self::User(uid))
                } else if let Some(gid_str) = principal.strip_prefix("group:") {
                    if gid_str.is_empty() || !gid_str.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(AclError::invalid_argument(
                            "POSIX group principal must be 'group:<gid>' with a numeric gid",
                        ));
                    }
                    let gid = gid_str
                        .parse::<u32>()
                        .map_err(|_| AclError::invalid_argument("POSIX group gid overflows u32"))?;
                    if gid == u32::MAX {
                        return Err(AclError::invalid_argument(
                            "POSIX group id must not be ACL_UNDEFINED_ID",
                        ));
                    }
                    Ok(Self::NamedGroup(gid))
                } else {
                    Err(AclError::invalid_argument(
                        "invalid POSIX ACL principal; expected owner, group, other, mask, user:<uid>, or group:<gid>",
                    ))
                }
            }
        }
    }

    /// Returns the canonical string representation of this principal.
    #[must_use]
    pub fn canonical_string(&self) -> String {
        match self {
            Self::Owner => "owner".to_owned(),
            Self::Group => "group".to_owned(),
            Self::Other => "other".to_owned(),
            Self::Mask => "mask".to_owned(),
            Self::User(uid) => format!("user:{uid}"),
            Self::NamedGroup(gid) => format!("group:{gid}"),
            Self::Sid(sid) => sid.clone(),
        }
    }
}

/// Cross-platform read/write/execute permission triple for an [`AclEntry`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct AclPermission {
    /// Read permission.
    pub read: bool,
    /// Write permission.
    pub write: bool,
    /// Execute / traverse permission.
    pub execute: bool,
}

impl AclPermission {
    /// Converts a POSIX 3-bit `rwx` nibble (`0..=7`) into [`AclPermission`].
    #[must_use]
    pub const fn from_posix_bits(bits: u32) -> Self {
        Self {
            read: (bits & 0b100) != 0,
            write: (bits & 0b010) != 0,
            execute: (bits & 0b001) != 0,
        }
    }

    /// Converts [`AclPermission`] into a POSIX 3-bit `rwx` nibble (`0..=7`).
    #[must_use]
    pub const fn to_posix_bits(self) -> u32 {
        let mut bits = 0u32;
        if self.read {
            bits |= 0b100;
        }
        if self.write {
            bits |= 0b010;
        }
        if self.execute {
            bits |= 0b001;
        }
        bits
    }
}

/// A single cross-platform ACL entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AclEntry {
    /// Principal identifier (`"owner"`, `"group"`, `"other"`, `"mask"`,
    /// `"user:<uid>"`, `"group:<gid>"` on POSIX; SID string on Windows).
    pub principal: String,
    /// `true` for allow ACEs, `false` for deny ACEs (unsupported on POSIX).
    pub allow: bool,
    /// Read access granted (or denied when `allow` is `false`).
    pub read: bool,
    /// Write access granted (or denied when `allow` is `false`).
    pub write: bool,
    /// Execute/traverse access granted (or denied when `allow` is `false`).
    pub execute: bool,
    /// Optional platform-native bitmask (`0..=7` on POSIX, Win32 `ACCESS_MASK` on Windows).
    pub raw_mask: Option<u32>,
}

impl AclEntry {
    /// Returns the [`AclPermission`] summary for this entry.
    #[must_use]
    pub const fn permissions(&self) -> AclPermission {
        AclPermission {
            read: self.read,
            write: self.write,
            execute: self.execute,
        }
    }
}

/// Snapshot ACL information returned by [`get_acl`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AclInfo {
    /// Platform ACL scheme for [`Self::entries`].
    pub scheme: AclScheme,
    /// POSIX mode bits (`0o7777`) when available on Unix, or `None` on Windows.
    pub mode: Option<u32>,
    /// Ordered ACL entries.
    pub entries: Vec<AclEntry>,
}

/// Options controlling [`set_acl`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetAclOptions {
    /// Optional expected ACL scheme; fails with [`AclErrorCode::Unsupported`]
    /// if the requested scheme is unsupported on the current platform.
    pub scheme: Option<AclScheme>,
    /// Follow symbolic links instead of refusing them (default: `false`).
    pub follow_symlinks: bool,
    /// Replace existing ACL entries rather than merging (default: `true`).
    pub replace: bool,
}

impl Default for SetAclOptions {
    fn default() -> Self {
        Self {
            scheme: None,
            follow_symlinks: false,
            replace: true,
        }
    }
}

fn is_path_sep(byte: u8) -> bool {
    byte == b'/' || (cfg!(windows) && byte == b'\\')
}

pub(crate) fn validate_path(path: &Path) -> Result<(), AclError> {
    let os = path.as_os_str();
    if os.is_empty() {
        return Err(AclError::invalid_argument("path must not be empty"));
    }
    if os.as_encoded_bytes().contains(&0) {
        return Err(AclError::invalid_argument(
            "path must not contain a NUL byte",
        ));
    }
    Ok(())
}

fn has_trailing_dot_segment(path: &Path) -> bool {
    let mut bytes = path.as_os_str().as_encoded_bytes();
    while bytes.len() > 1 && is_path_sep(bytes[bytes.len() - 1]) {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes.ends_with(b"/.") || (cfg!(windows) && bytes.ends_with(b"\\."))
}

pub(crate) fn normalize_no_follow_path(path: &Path) -> Result<Cow<'_, Path>, AclError> {
    if has_trailing_dot_segment(path) {
        return Err(AclError::invalid_argument(
            "path must not end with a trailing '.' segment",
        ));
    }
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.last().copied().is_some_and(is_path_sep) {
        let normalized: PathBuf = path.components().collect();
        return Ok(Cow::Owned(normalized));
    }
    Ok(Cow::Borrowed(path))
}

pub(crate) fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn mode_info_from_metadata(meta: &Metadata) -> ModeInfo {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let raw_mode = meta.mode();
        ModeInfo {
            mode: raw_mode,
            permissions: raw_mode & 0o7777,
            owner: Some(meta.uid()),
            group: Some(meta.gid()),
            readonly: meta.permissions().readonly(),
        }
    }
    #[cfg(not(unix))]
    {
        let readonly = meta.permissions().readonly();
        let perms = if readonly { 0o444 } else { 0o644 };
        ModeInfo {
            mode: perms,
            permissions: perms,
            owner: None,
            group: None,
            readonly,
        }
    }
}

/// Reads file mode and ownership metadata for `path`.
///
/// When `follow_symlinks` is `false`, inspects the link itself via
/// [`fs::symlink_metadata`] (stripping trailing separators so symlinks are not
/// dereferenced). When `follow_symlinks` is `true`, resolves symbolic links via
/// [`fs::metadata`].
pub fn get_mode(path: impl AsRef<Path>, follow_symlinks: bool) -> Result<ModeInfo, AclError> {
    let path = path.as_ref();
    validate_path(path)?;

    let meta = if follow_symlinks {
        fs::metadata(path).map_err(map_io_error)?
    } else {
        let norm = normalize_no_follow_path(path)?;
        fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?
    };
    Ok(mode_info_from_metadata(&meta))
}

/// Sets file mode permissions on `path`.
///
/// Validates `mode <= 0o7777` (rejecting out-of-range values with
/// [`AclErrorCode::InvalidArgument`]). When `follow_symlinks` is `false`,
/// refuses symbolic links with [`AclErrorCode::SymlinkRefused`].
///
/// On Unix, applies the full `0o7777` mode via [`fs::set_permissions`]. On
/// Windows, rejects special bits (`mode & !0o777 != 0`) with
/// [`AclErrorCode::Unsupported`] and maps the owner write bit (`0o200`) to
/// the read-only attribute.
pub fn set_mode(path: impl AsRef<Path>, mode: u32, follow_symlinks: bool) -> Result<(), AclError> {
    let path = path.as_ref();
    validate_path(path)?;

    if mode > 0o7777 {
        return Err(AclError::invalid_argument(
            "mode must be within 0o0000..=0o7777",
        ));
    }

    #[cfg(not(unix))]
    if (mode & !0o777) != 0 {
        return Err(AclError::unsupported(
            "special POSIX mode bits (setuid/setgid/sticky) are not supported on this platform",
        ));
    }

    let target = if follow_symlinks {
        Cow::Borrowed(path)
    } else {
        let norm = normalize_no_follow_path(path)?;
        let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) {
            return Err(AclError::symlink_refused(
                "refusing to set mode on symbolic link",
            ));
        }
        norm
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        let perms = fs::Permissions::from_mode(mode);
        if follow_symlinks {
            fs::set_permissions(target.as_ref(), perms).map_err(map_io_error)
        } else {
            let mut open_opts = fs::OpenOptions::new();
            open_opts
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
            match open_opts.open(target.as_ref()) {
                Ok(file) => file.set_permissions(perms).map_err(map_io_error),
                Err(err) if err.raw_os_error() == Some(libc::ELOOP) => Err(
                    AclError::symlink_refused("refusing to set mode on symbolic link"),
                ),
                Err(ref err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                    // FS-02: never fall back to path-based `chmod` after an
                    // `lstat` — a symlink swap in between retargets it. The
                    // no-follow handle could not be opened, so refuse rather
                    // than race; callers fix readability and retry.
                    Err(AclError::unsupported(
                        "cannot open non-follow target to set mode safely; fix readability and retry",
                    ))
                }
                Err(err) => Err(map_io_error(err)),
            }
        }
    }

    #[cfg(not(unix))]
    {
        if follow_symlinks {
            let mut perms = fs::metadata(target.as_ref())
                .map_err(map_io_error)?
                .permissions();
            perms.set_readonly((mode & 0o200) == 0);
            fs::set_permissions(target.as_ref(), perms).map_err(map_io_error)
        } else {
            #[cfg(windows)]
            {
                return crate::fs::acl::windows::set_readonly_nofollow(
                    target.as_ref(),
                    (mode & 0o200) == 0,
                );
            }
            #[cfg(not(windows))]
            {
                let _ = target;
                Err(AclError::unsupported(
                    "no-follow set_mode is not supported on this platform",
                ))
            }
        }
    }
}

/// Inspects the ACL of `path`.
///
/// * On POSIX platforms, returns [`AclScheme::Posix`] with `owner`, `group`,
///   and `other` entries derived from mode bits, plus any extended
///   `system.posix_acl_access` entries on Linux.
/// * On Windows, returns [`AclScheme::Windows`] with DACL ACEs from
///   `GetNamedSecurityInfoW`.
pub fn get_acl(path: impl AsRef<Path>, follow_symlinks: bool) -> Result<AclInfo, AclError> {
    let path = path.as_ref();
    #[cfg(unix)]
    {
        posix_acl::get_acl_unix(path, follow_symlinks)
    }
    #[cfg(windows)]
    {
        windows::get_acl_windows(path, follow_symlinks)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, follow_symlinks);
        Err(AclError::unsupported(
            "ACLs are not supported on this platform",
        ))
    }
}

/// Updates the ACL of `path` according to `opts`.
///
/// Explicitly fails with [`AclErrorCode::Unsupported`] if `opts.scheme`
/// requests a scheme unsupported on the host OS, if deny entries
/// (`allow: false`) are supplied on POSIX, or if extended POSIX ACL entries are
/// supplied on a platform or filesystem that does not support them. Refuses
/// symbolic links with [`AclErrorCode::SymlinkRefused`] when
/// `opts.follow_symlinks` is `false`.
pub fn set_acl(
    path: impl AsRef<Path>,
    entries: &[AclEntry],
    opts: SetAclOptions,
) -> Result<(), AclError> {
    let path = path.as_ref();
    #[cfg(unix)]
    {
        posix_acl::set_acl_unix(path, entries, opts)
    }
    #[cfg(windows)]
    {
        windows::set_acl_windows(path, entries, opts)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, entries, opts);
        Err(AclError::unsupported(
            "ACLs are not supported on this platform",
        ))
    }
}

/// Decodes a Win32 `ACCESS_MASK` into `(read, write, execute)` booleans without
/// misclassifying shared `READ_CONTROL | SYNCHRONIZE` (`0x0012_0000`) or
/// `FILE_READ_ATTRIBUTES` (`0x0080`) bits across `FILE_GENERIC_*` constants.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn decode_windows_access_mask(mask: u32) -> (bool, bool, bool) {
    const FILE_READ_DATA: u32 = 0x0000_0001;
    const FILE_WRITE_DATA: u32 = 0x0000_0002;
    const FILE_APPEND_DATA: u32 = 0x0000_0004;
    const FILE_EXECUTE: u32 = 0x0000_0020;
    const FILE_GENERIC_READ: u32 = 0x0012_0089;
    const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
    const FILE_GENERIC_EXECUTE: u32 = 0x0012_00A0;
    const GENERIC_ALL: u32 = 0x1000_0000;
    const GENERIC_EXECUTE: u32 = 0x2000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const GENERIC_READ: u32 = 0x8000_0000;

    let read = (mask & FILE_GENERIC_READ) == FILE_GENERIC_READ
        || (mask & (FILE_READ_DATA | GENERIC_READ | GENERIC_ALL)) != 0;
    let write = (mask & FILE_GENERIC_WRITE) == FILE_GENERIC_WRITE
        || (mask & (FILE_WRITE_DATA | FILE_APPEND_DATA | GENERIC_WRITE | GENERIC_ALL)) != 0;
    let execute = (mask & FILE_GENERIC_EXECUTE) == FILE_GENERIC_EXECUTE
        || (mask & (FILE_EXECUTE | GENERIC_EXECUTE | GENERIC_ALL)) != 0;
    (read, write, execute)
}

/// Orders explicit Windows DACL entries in canonical Windows NT order:
/// all explicit `ACCESS_DENIED_ACE` entries (`allow == false`) precede all
/// explicit `ACCESS_ALLOWED_ACE` entries (`allow == true`), preserving
/// relative order within each bucket.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn canonical_windows_ace_partition(entries: Vec<AclEntry>) -> Vec<AclEntry> {
    let mut denied = Vec::with_capacity(entries.len());
    let mut allowed = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.allow {
            allowed.push(entry);
        } else {
            denied.push(entry);
        }
    }
    denied.extend(allowed);
    denied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(principal: &str, r: bool, w: bool, x: bool) -> AclEntry {
        AclEntry {
            principal: principal.to_owned(),
            allow: true,
            read: r,
            write: w,
            execute: x,
            raw_mask: None,
        }
    }

    #[test]
    fn posix_acl_binary_roundtrip_and_mask_synthesis() {
        let input = vec![
            entry("owner", true, true, false),
            entry("group", true, false, false),
            entry("other", false, false, false),
            entry("user:1000", true, true, true),
            entry("group:42", true, false, true),
        ];

        let encoded = encode_posix_acl_xattr(&input).unwrap();
        // Header (4) + 6 entries * 8 bytes (owner, user:1000, group, group:42, synthesized mask, other)
        assert_eq!(encoded.len(), 4 + 6 * 8);
        assert_eq!(&encoded[..4], &2u32.to_le_bytes());

        let decoded = parse_posix_acl_xattr(&encoded).unwrap();
        assert_eq!(decoded.len(), 6);
        assert_eq!(decoded[0].principal, "owner");
        assert_eq!(decoded[0].raw_mask, Some(6));
        assert_eq!(decoded[1].principal, "user:1000");
        assert_eq!(decoded[1].raw_mask, Some(7));
        assert_eq!(decoded[2].principal, "group");
        assert_eq!(decoded[2].raw_mask, Some(4));
        assert_eq!(decoded[3].principal, "group:42");
        assert_eq!(decoded[3].raw_mask, Some(5));
        assert_eq!(decoded[4].principal, "mask");
        assert_eq!(decoded[4].raw_mask, Some(7));
        assert_eq!(decoded[5].principal, "other");
        assert_eq!(decoded[5].raw_mask, Some(0));
    }

    #[test]
    fn posix_acl_parser_rejects_malformed_payloads() {
        // Too short
        assert_eq!(
            parse_posix_acl_xattr(&[2, 0]).unwrap_err().code(),
            AclErrorCode::InvalidArgument
        );
        // Unaligned entry length
        assert_eq!(
            parse_posix_acl_xattr(&[2, 0, 0, 0, 1, 0, 6])
                .unwrap_err()
                .code(),
            AclErrorCode::InvalidArgument
        );
        // Unsupported version
        assert_eq!(
            parse_posix_acl_xattr(&1u32.to_le_bytes())
                .unwrap_err()
                .code(),
            AclErrorCode::Unsupported
        );
        // Unknown tag
        let mut bad_tag = vec![2, 0, 0, 0];
        bad_tag.extend_from_slice(&0x0099u16.to_le_bytes());
        bad_tag.extend_from_slice(&0x0004u16.to_le_bytes());
        bad_tag.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            parse_posix_acl_xattr(&bad_tag).unwrap_err().code(),
            AclErrorCode::InvalidArgument
        );
        // Permission bits > 7
        let mut bad_perm = vec![2, 0, 0, 0];
        bad_perm.extend_from_slice(&0x0001u16.to_le_bytes());
        bad_perm.extend_from_slice(&0x0008u16.to_le_bytes());
        bad_perm.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            parse_posix_acl_xattr(&bad_perm).unwrap_err().code(),
            AclErrorCode::InvalidArgument
        );
        // Duplicate principal
        let mut dup = vec![2, 0, 0, 0];
        for _ in 0..2 {
            dup.extend_from_slice(&0x0001u16.to_le_bytes());
            dup.extend_from_slice(&0x0006u16.to_le_bytes());
            dup.extend_from_slice(&u32::MAX.to_le_bytes());
        }
        assert_eq!(
            parse_posix_acl_xattr(&dup).unwrap_err().code(),
            AclErrorCode::InvalidArgument
        );
    }

    #[test]
    fn posix_acl_encoder_rejects_deny_and_invalid_principals() {
        let deny = vec![AclEntry {
            principal: "owner".to_owned(),
            allow: false,
            read: true,
            write: false,
            execute: false,
            raw_mask: None,
        }];
        assert_eq!(
            encode_posix_acl_xattr(&deny).unwrap_err().code(),
            AclErrorCode::Unsupported
        );

        let bad_principal = vec![entry("user:not-a-number", true, false, false)];
        assert_eq!(
            encode_posix_acl_xattr(&bad_principal).unwrap_err().code(),
            AclErrorCode::InvalidArgument
        );

        let missing_other = vec![
            entry("owner", true, true, false),
            entry("group", true, false, false),
        ];
        assert_eq!(
            encode_posix_acl_xattr(&missing_other).unwrap_err().code(),
            AclErrorCode::InvalidArgument
        );
    }

    #[test]
    fn windows_access_mask_decoding_avoids_shared_control_bit_overlap() {
        const FILE_GENERIC_READ: u32 = 0x0012_0089;
        const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
        const FILE_GENERIC_EXECUTE: u32 = 0x0012_00A0;
        const READ_CONTROL_SYNC: u32 = 0x0012_0000;
        const FILE_APPEND_DATA: u32 = 0x0000_0004;
        const GENERIC_ALL: u32 = 0x1000_0000;

        assert_eq!(
            decode_windows_access_mask(FILE_GENERIC_READ),
            (true, false, false)
        );
        assert_eq!(
            decode_windows_access_mask(FILE_GENERIC_WRITE),
            (false, true, false)
        );
        assert_eq!(
            decode_windows_access_mask(FILE_GENERIC_EXECUTE),
            (false, false, true)
        );
        assert_eq!(
            decode_windows_access_mask(READ_CONTROL_SYNC),
            (false, false, false)
        );
        assert_eq!(
            decode_windows_access_mask(FILE_APPEND_DATA),
            (false, true, false)
        );
        assert_eq!(decode_windows_access_mask(GENERIC_ALL), (true, true, true));
    }

    #[test]
    fn windows_canonical_ace_partition_places_explicit_denies_before_allows() {
        let entries = vec![
            entry("S-1-1-0", true, true, false),
            entry("S-1-5-32-544", true, true, true),
            AclEntry {
                principal: "S-1-5-18".to_owned(),
                allow: false,
                read: false,
                write: true,
                execute: false,
                raw_mask: None,
            },
        ];
        let ordered = canonical_windows_ace_partition(entries);
        assert!(!ordered[0].allow);
        assert_eq!(ordered[0].principal, "S-1-5-18");
        assert!(ordered[1].allow);
        assert!(ordered[2].allow);
    }
}
