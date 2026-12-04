//! Bounded extended attribute (`xattr`) wrappers for Linux and macOS.
//!
//! All `unsafe` FFI calls are confined to four minimal wrapper functions with
//! explicit `// SAFETY:` invariants. Non-Linux/macOS platforms return
//! [`AclErrorCode::Unsupported`](crate::fs::acl::AclErrorCode::Unsupported).

use std::path::Path;

use crate::fs::acl::error::AclError;

/// Maximum byte size permitted for an extended attribute value or name list (64 KiB).
pub const MAX_XATTR_SIZE: usize = 64 * 1024;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod platform {
    use std::ffi::{CStr, CString};
    use std::fs;
    use std::io;
    use std::path::Path;

    use crate::fs::acl::error::{AclError, map_io_error};
    use crate::fs::acl::{is_symlink_or_reparse, normalize_no_follow_path, validate_path};

    use super::MAX_XATTR_SIZE;

    const MAX_ERANGE_RETRIES: usize = 4;

    fn path_to_cstring(path: &Path) -> Result<CString, AclError> {
        CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| AclError::invalid_argument("path must not contain an interior NUL byte"))
    }

    fn validate_name(name: &str) -> Result<CString, AclError> {
        if name.is_empty() {
            return Err(AclError::invalid_argument(
                "extended attribute name must not be empty",
            ));
        }
        if name.len() > MAX_XATTR_SIZE {
            return Err(AclError::limit_exceeded(
                "extended attribute name exceeds maximum size",
            ));
        }
        CString::new(name).map_err(|_| {
            AclError::invalid_argument("extended attribute name must not contain a NUL byte")
        })
    }

    fn is_enodata(errno: i32) -> bool {
        #[cfg(target_os = "macos")]
        {
            errno == libc::ENOATTR || errno == libc::ENODATA
        }
        #[cfg(target_os = "linux")]
        {
            errno == libc::ENODATA
        }
    }

    fn map_xattr_os_error(err: io::Error) -> AclError {
        if let Some(errno) = err.raw_os_error()
            && (errno == libc::ENOTSUP || errno == libc::EOPNOTSUPP)
        {
            return AclError::unsupported(
                "extended attributes are not supported on this filesystem",
            );
        }
        map_io_error(err)
    }

    #[cfg(target_os = "linux")]
    #[allow(unsafe_code)]
    fn raw_listxattr(
        path: &CStr,
        buf: *mut libc::c_char,
        size: usize,
        follow_symlinks: bool,
    ) -> libc::ssize_t {
        // SAFETY: `path` is a valid NUL-terminated `CStr`. When `size == 0`,
        // `buf` may be null per Linux `listxattr(2)`; otherwise `buf` points to
        // a caller-owned mutable buffer of at least `size` bytes.
        unsafe {
            if follow_symlinks {
                libc::listxattr(path.as_ptr(), buf, size)
            } else {
                libc::llistxattr(path.as_ptr(), buf, size)
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn raw_listxattr(
        path: &CStr,
        buf: *mut libc::c_char,
        size: usize,
        follow_symlinks: bool,
    ) -> libc::ssize_t {
        let flags = if follow_symlinks {
            0
        } else {
            libc::XATTR_NOFOLLOW
        };
        // SAFETY: `path` is a valid NUL-terminated `CStr`. When `size == 0`,
        // `buf` may be null per macOS `listxattr(2)`; otherwise `buf` points to
        // a caller-owned mutable buffer of at least `size` bytes.
        unsafe { libc::listxattr(path.as_ptr(), buf, size, flags) }
    }

    #[cfg(target_os = "linux")]
    #[allow(unsafe_code)]
    fn raw_getxattr(
        path: &CStr,
        name: &CStr,
        buf: *mut libc::c_void,
        size: usize,
        follow_symlinks: bool,
    ) -> libc::ssize_t {
        // SAFETY: `path` and `name` are valid NUL-terminated `CStr`s. When
        // `size == 0`, `buf` may be null per Linux `getxattr(2)`; otherwise
        // `buf` points to a caller-owned mutable buffer of at least `size` bytes.
        unsafe {
            if follow_symlinks {
                libc::getxattr(path.as_ptr(), name.as_ptr(), buf, size)
            } else {
                libc::lgetxattr(path.as_ptr(), name.as_ptr(), buf, size)
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn raw_getxattr(
        path: &CStr,
        name: &CStr,
        buf: *mut libc::c_void,
        size: usize,
        follow_symlinks: bool,
    ) -> libc::ssize_t {
        let flags = if follow_symlinks {
            0
        } else {
            libc::XATTR_NOFOLLOW
        };
        // SAFETY: `path` and `name` are valid NUL-terminated `CStr`s. When
        // `size == 0`, `buf` may be null per macOS `getxattr(2)`; otherwise
        // `buf` points to a caller-owned mutable buffer of at least `size` bytes.
        unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), buf, size, 0, flags) }
    }

    #[cfg(target_os = "linux")]
    #[allow(unsafe_code)]
    fn raw_setxattr(
        path: &CStr,
        name: &CStr,
        value: *const libc::c_void,
        size: usize,
        follow_symlinks: bool,
    ) -> libc::c_int {
        // SAFETY: `path` and `name` are valid NUL-terminated `CStr`s, and
        // `value` points to a readable byte slice of `size` bytes (or a
        // non-null dangling pointer when `size == 0`).
        unsafe {
            if follow_symlinks {
                libc::setxattr(path.as_ptr(), name.as_ptr(), value, size, 0)
            } else {
                libc::lsetxattr(path.as_ptr(), name.as_ptr(), value, size, 0)
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn raw_setxattr(
        path: &CStr,
        name: &CStr,
        value: *const libc::c_void,
        size: usize,
        follow_symlinks: bool,
    ) -> libc::c_int {
        let flags = if follow_symlinks {
            0
        } else {
            libc::XATTR_NOFOLLOW
        };
        // SAFETY: `path` and `name` are valid NUL-terminated `CStr`s, and
        // `value` points to a readable byte slice of `size` bytes (or a
        // non-null dangling pointer when `size == 0`).
        unsafe { libc::setxattr(path.as_ptr(), name.as_ptr(), value, size, 0, flags) }
    }

    #[cfg(target_os = "linux")]
    #[allow(unsafe_code)]
    fn raw_removexattr(path: &CStr, name: &CStr, follow_symlinks: bool) -> libc::c_int {
        // SAFETY: `path` and `name` are valid NUL-terminated `CStr`s.
        unsafe {
            if follow_symlinks {
                libc::removexattr(path.as_ptr(), name.as_ptr())
            } else {
                libc::lremovexattr(path.as_ptr(), name.as_ptr())
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    fn raw_removexattr(path: &CStr, name: &CStr, follow_symlinks: bool) -> libc::c_int {
        let flags = if follow_symlinks {
            0
        } else {
            libc::XATTR_NOFOLLOW
        };
        // SAFETY: `path` and `name` are valid NUL-terminated `CStr`s.
        unsafe { libc::removexattr(path.as_ptr(), name.as_ptr(), flags) }
    }

    pub(crate) fn list_xattrs(path: &Path, follow_symlinks: bool) -> Result<Vec<String>, AclError> {
        validate_path(path)?;
        let target = if follow_symlinks {
            std::borrow::Cow::Borrowed(path)
        } else {
            normalize_no_follow_path(path)?
        };
        let c_path = path_to_cstring(target.as_ref())?;

        for attempt in 0..MAX_ERANGE_RETRIES {
            let needed = raw_listxattr(&c_path, std::ptr::null_mut(), 0, follow_symlinks);
            if needed < 0 {
                return Err(map_xattr_os_error(io::Error::last_os_error()));
            }
            if needed == 0 {
                return Ok(Vec::new());
            }
            let needed_len = usize::try_from(needed)
                .map_err(|_| AclError::limit_exceeded("extended attribute list size overflow"))?;
            if needed_len > MAX_XATTR_SIZE {
                return Err(AclError::limit_exceeded(
                    "extended attribute list exceeds 64 KiB limit",
                ));
            }
            // Grow slightly on retry after ERANGE while staying strictly within MAX_XATTR_SIZE.
            let alloc_len = if attempt == 0 {
                needed_len
            } else {
                needed_len.saturating_mul(2).min(MAX_XATTR_SIZE)
            };
            let mut buf = vec![0u8; alloc_len];
            let actual = raw_listxattr(
                &c_path,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                follow_symlinks,
            );
            if actual < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ERANGE) {
                    continue;
                }
                return Err(map_xattr_os_error(err));
            }
            let actual_len = usize::try_from(actual)
                .map_err(|_| AclError::limit_exceeded("extended attribute list size overflow"))?;
            if actual_len > buf.len() {
                return Err(AclError::limit_exceeded(
                    "extended attribute list length exceeded allocated buffer",
                ));
            }

            let mut names = Vec::new();
            for raw in buf[..actual_len].split(|&b| b == 0) {
                if raw.is_empty() {
                    continue;
                }
                let name = String::from_utf8(raw.to_vec()).map_err(|_| {
                    AclError::invalid_argument("extended attribute name is not valid UTF-8")
                })?;
                names.push(name);
            }
            names.sort();
            return Ok(names);
        }

        Err(AclError::limit_exceeded(
            "extended attribute list changed concurrently beyond retry limit",
        ))
    }

    pub(crate) fn get_xattr(
        path: &Path,
        name: &str,
        follow_symlinks: bool,
    ) -> Result<Option<Vec<u8>>, AclError> {
        validate_path(path)?;
        let c_name = validate_name(name)?;
        let target = if follow_symlinks {
            std::borrow::Cow::Borrowed(path)
        } else {
            normalize_no_follow_path(path)?
        };
        let c_path = path_to_cstring(target.as_ref())?;

        for attempt in 0..MAX_ERANGE_RETRIES {
            let needed = raw_getxattr(&c_path, &c_name, std::ptr::null_mut(), 0, follow_symlinks);
            if needed < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error().is_some_and(is_enodata) {
                    return Ok(None);
                }
                return Err(map_xattr_os_error(err));
            }
            if needed == 0 {
                return Ok(Some(Vec::new()));
            }
            let needed_len = usize::try_from(needed)
                .map_err(|_| AclError::limit_exceeded("extended attribute value size overflow"))?;
            if needed_len > MAX_XATTR_SIZE {
                return Err(AclError::limit_exceeded(
                    "extended attribute value exceeds 64 KiB limit",
                ));
            }
            let alloc_len = if attempt == 0 {
                needed_len
            } else {
                needed_len.saturating_mul(2).min(MAX_XATTR_SIZE)
            };
            let mut buf = vec![0u8; alloc_len];
            let actual = raw_getxattr(
                &c_path,
                &c_name,
                buf.as_mut_ptr().cast::<libc::c_void>(),
                buf.len(),
                follow_symlinks,
            );
            if actual < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error().is_some_and(is_enodata) {
                    return Ok(None);
                }
                if err.raw_os_error() == Some(libc::ERANGE) {
                    continue;
                }
                return Err(map_xattr_os_error(err));
            }
            let actual_len = usize::try_from(actual)
                .map_err(|_| AclError::limit_exceeded("extended attribute value size overflow"))?;
            if actual_len > buf.len() {
                return Err(AclError::limit_exceeded(
                    "extended attribute value exceeded allocated buffer",
                ));
            }
            buf.truncate(actual_len);
            return Ok(Some(buf));
        }

        Err(AclError::limit_exceeded(
            "extended attribute value changed concurrently beyond retry limit",
        ))
    }

    pub(crate) fn set_xattr(
        path: &Path,
        name: &str,
        value: &[u8],
        follow_symlinks: bool,
    ) -> Result<(), AclError> {
        validate_path(path)?;
        let c_name = validate_name(name)?;
        if value.len() > MAX_XATTR_SIZE {
            return Err(AclError::limit_exceeded(
                "extended attribute value exceeds 64 KiB limit",
            ));
        }
        let target = if follow_symlinks {
            std::borrow::Cow::Borrowed(path)
        } else {
            let norm = normalize_no_follow_path(path)?;
            let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
            if is_symlink_or_reparse(&meta) {
                return Err(AclError::symlink_refused(
                    "refusing to set extended attribute on symbolic link",
                ));
            }
            norm
        };
        let c_path = path_to_cstring(target.as_ref())?;

        let rc = raw_setxattr(
            &c_path,
            &c_name,
            value.as_ptr().cast::<libc::c_void>(),
            value.len(),
            follow_symlinks,
        );
        if rc == 0 {
            Ok(())
        } else {
            Err(map_xattr_os_error(io::Error::last_os_error()))
        }
    }

    pub(crate) fn remove_xattr(
        path: &Path,
        name: &str,
        follow_symlinks: bool,
    ) -> Result<(), AclError> {
        validate_path(path)?;
        let c_name = validate_name(name)?;
        let target = if follow_symlinks {
            std::borrow::Cow::Borrowed(path)
        } else {
            let norm = normalize_no_follow_path(path)?;
            let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
            if is_symlink_or_reparse(&meta) {
                return Err(AclError::symlink_refused(
                    "refusing to remove extended attribute on symbolic link",
                ));
            }
            norm
        };
        let c_path = path_to_cstring(target.as_ref())?;

        let rc = raw_removexattr(&c_path, &c_name, follow_symlinks);
        if rc == 0 {
            Ok(())
        } else {
            let err = io::Error::last_os_error();
            if err.raw_os_error().is_some_and(is_enodata) {
                return Err(AclError::NotFound {
                    reason: "extended attribute not found".to_owned(),
                    source: Some(err),
                });
            }
            Err(map_xattr_os_error(err))
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use std::path::Path;

    use crate::fs::acl::error::AclError;
    use crate::fs::acl::validate_path;

    use super::MAX_XATTR_SIZE;

    fn validate_name_only(name: &str) -> Result<(), AclError> {
        if name.is_empty() {
            return Err(AclError::invalid_argument(
                "extended attribute name must not be empty",
            ));
        }
        if name.as_bytes().contains(&0) {
            return Err(AclError::invalid_argument(
                "extended attribute name must not contain a NUL byte",
            ));
        }
        if name.len() > MAX_XATTR_SIZE {
            return Err(AclError::limit_exceeded(
                "extended attribute name exceeds maximum size",
            ));
        }
        Ok(())
    }

    pub(crate) fn list_xattrs(
        path: &Path,
        _follow_symlinks: bool,
    ) -> Result<Vec<String>, AclError> {
        validate_path(path)?;
        Err(AclError::unsupported(
            "extended attributes are not supported on this platform",
        ))
    }

    pub(crate) fn get_xattr(
        path: &Path,
        name: &str,
        _follow_symlinks: bool,
    ) -> Result<Option<Vec<u8>>, AclError> {
        validate_path(path)?;
        validate_name_only(name)?;
        Err(AclError::unsupported(
            "extended attributes are not supported on this platform",
        ))
    }

    pub(crate) fn set_xattr(
        path: &Path,
        name: &str,
        value: &[u8],
        _follow_symlinks: bool,
    ) -> Result<(), AclError> {
        validate_path(path)?;
        validate_name_only(name)?;
        if value.len() > MAX_XATTR_SIZE {
            return Err(AclError::limit_exceeded(
                "extended attribute value exceeds 64 KiB limit",
            ));
        }
        Err(AclError::unsupported(
            "extended attributes are not supported on this platform",
        ))
    }

    pub(crate) fn remove_xattr(
        path: &Path,
        name: &str,
        _follow_symlinks: bool,
    ) -> Result<(), AclError> {
        validate_path(path)?;
        validate_name_only(name)?;
        Err(AclError::unsupported(
            "extended attributes are not supported on this platform",
        ))
    }
}

/// Lists all extended attribute names on `path`, sorted lexicographically.
///
/// Bounded to [`MAX_XATTR_SIZE`] (64 KiB) with automatic `ERANGE` retry up to
/// the cap. Returns [`AclErrorCode::Unsupported`](crate::fs::acl::AclErrorCode::Unsupported)
/// on platforms or filesystems without extended attribute support.
pub fn list_xattrs(path: impl AsRef<Path>, follow_symlinks: bool) -> Result<Vec<String>, AclError> {
    platform::list_xattrs(path.as_ref(), follow_symlinks)
}

/// Reads the raw bytes of extended attribute `name` on `path`.
///
/// Returns `Ok(None)` when the attribute is absent (`ENODATA` / `ENOATTR`).
/// Bounded to [`MAX_XATTR_SIZE`] (64 KiB).
pub fn get_xattr(
    path: impl AsRef<Path>,
    name: impl AsRef<str>,
    follow_symlinks: bool,
) -> Result<Option<Vec<u8>>, AclError> {
    platform::get_xattr(path.as_ref(), name.as_ref(), follow_symlinks)
}

/// Sets extended attribute `name` to `value` on `path`.
///
/// Rejects values larger than [`MAX_XATTR_SIZE`] (64 KiB) with
/// [`AclErrorCode::LimitExceeded`](crate::fs::acl::AclErrorCode::LimitExceeded), and
/// refuses symbolic links when `follow_symlinks` is `false` with
/// [`AclErrorCode::SymlinkRefused`](crate::fs::acl::AclErrorCode::SymlinkRefused).
pub fn set_xattr(
    path: impl AsRef<Path>,
    name: impl AsRef<str>,
    value: impl AsRef<[u8]>,
    follow_symlinks: bool,
) -> Result<(), AclError> {
    platform::set_xattr(
        path.as_ref(),
        name.as_ref(),
        value.as_ref(),
        follow_symlinks,
    )
}

/// Removes extended attribute `name` from `path`.
///
/// Refuses symbolic links when `follow_symlinks` is `false` with
/// [`AclErrorCode::SymlinkRefused`](crate::fs::acl::AclErrorCode::SymlinkRefused), and
/// maps missing attributes to
/// [`AclErrorCode::NotFound`](crate::fs::acl::AclErrorCode::NotFound).
pub fn remove_xattr(
    path: impl AsRef<Path>,
    name: impl AsRef<str>,
    follow_symlinks: bool,
) -> Result<(), AclError> {
    platform::remove_xattr(path.as_ref(), name.as_ref(), follow_symlinks)
}
