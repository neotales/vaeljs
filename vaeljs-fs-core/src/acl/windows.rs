//! Windows DACL inspection and modification via Win32 Security APIs.
//!
//! All `unsafe` FFI calls are confined to this module with explicit RAII
//! cleanup (`LocalFree`) and `// SAFETY:` invariants.

use std::ffi::c_void;
use std::fs;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, GetLastError,
    HLOCAL, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION,
    AclSizeInformation, AddAccessAllowedAce, AddAccessDeniedAce, DACL_SECURITY_INFORMATION, GetAce,
    GetAclInformation, GetLengthSid, InitializeAcl, IsValidSid, PSECURITY_DESCRIPTOR, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_EXECUTE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_DATA,
    FILE_WRITE_DATA,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ,
    GENERIC_WRITE,
};

use crate::acl::error::{AclError, map_io_error};
use crate::acl::{
    AclEntry, AclInfo, AclScheme, SetAclOptions, is_symlink_or_reparse, normalize_no_follow_path,
    validate_path,
};

const MAX_WINDOWS_ACL_BYTES: usize = 64 * 1024;

struct LocalFreeGuard(*mut c_void);

impl Drop for LocalFreeGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by a Win32 API (`GetNamedSecurityInfoW`,
            // `ConvertSidToStringSidW`, or `ConvertStringSidToSidW`) documented to
            // transfer ownership freed via `LocalFree`.
            unsafe {
                LocalFree(self.0 as HLOCAL);
            }
        }
    }
}

fn to_wide_z(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn str_to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn map_win32_error(code: u32) -> AclError {
    let io_err = std::io::Error::from_raw_os_error(i32::try_from(code).unwrap_or(i32::MAX));
    match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => AclError::NotFound {
            reason: "Windows security target not found".to_owned(),
            source: Some(io_err),
        },
        ERROR_ACCESS_DENIED => AclError::PermissionDenied {
            reason: "Windows security access denied".to_owned(),
            source: Some(io_err),
        },
        _ => AclError::Io {
            reason: format!("Windows security operation failed (Win32 error {code})"),
            source: Some(io_err),
        },
    }
}

#[allow(unsafe_code)]
fn sid_to_string(sid: PSID) -> Result<String, AclError> {
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
        return Err(AclError::invalid_argument("invalid Windows SID in ACE"));
    }
    let mut wide_ptr: *mut u16 = ptr::null_mut();
    // SAFETY: `sid` was validated with `IsValidSid`; `ConvertSidToStringSidW`
    // writes a `LocalAlloc`-allocated NUL-terminated UTF-16 string to `wide_ptr`.
    let ok = unsafe { ConvertSidToStringSidW(sid, &raw mut wide_ptr) };
    if ok == 0 || wide_ptr.is_null() {
        // SAFETY: `GetLastError` reads the calling thread's last error slot.
        return Err(map_win32_error(unsafe { GetLastError() }));
    }
    let _guard = LocalFreeGuard(wide_ptr.cast());
    let mut len = 0usize;
    // SAFETY: `wide_ptr` is NUL-terminated and valid until `_guard` drops.
    unsafe {
        while *wide_ptr.add(len) != 0 {
            len += 1;
            if len > 1024 {
                return Err(AclError::limit_exceeded("Windows SID string too long"));
            }
        }
        let slice = std::slice::from_raw_parts(wide_ptr, len);
        Ok(String::from_utf16_lossy(slice))
    }
}

fn entry_from_mask(principal: String, allow: bool, mask: u32) -> AclEntry {
    let read = (mask & (FILE_GENERIC_READ | FILE_READ_DATA | GENERIC_READ | GENERIC_ALL)) != 0;
    let write = (mask & (FILE_GENERIC_WRITE | FILE_WRITE_DATA | GENERIC_WRITE | GENERIC_ALL)) != 0;
    let execute =
        (mask & (FILE_GENERIC_EXECUTE | FILE_EXECUTE | GENERIC_EXECUTE | GENERIC_ALL)) != 0;
    AclEntry {
        principal,
        allow,
        read,
        write,
        execute,
        raw_mask: Some(mask),
    }
}

fn mask_from_entry(entry: &AclEntry) -> u32 {
    if let Some(raw) = entry.raw_mask {
        return raw;
    }
    let mut mask = 0u32;
    if entry.read {
        mask |= FILE_GENERIC_READ;
    }
    if entry.write {
        mask |= FILE_GENERIC_WRITE;
    }
    if entry.execute {
        mask |= FILE_GENERIC_EXECUTE;
    }
    mask
}

#[allow(unsafe_code)]
pub(crate) fn get_acl_windows(path: &Path, follow_symlinks: bool) -> Result<AclInfo, AclError> {
    validate_path(path)?;
    let target = if follow_symlinks {
        std::borrow::Cow::Borrowed(path)
    } else {
        let norm = normalize_no_follow_path(path)?;
        let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) {
            return Err(AclError::symlink_refused(
                "refusing to inspect Windows DACL through symbolic link",
            ));
        }
        norm
    };

    let wide = to_wide_z(target.as_ref());
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();

    // SAFETY: `wide` is NUL-terminated UTF-16; `dacl` and `sd` receive output
    // pointers where `sd` must be freed via `LocalFree`.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut dacl,
            ptr::null_mut(),
            &raw mut sd,
        )
    };
    let _sd_guard = LocalFreeGuard(sd);
    if rc != ERROR_SUCCESS {
        return Err(map_win32_error(rc));
    }

    if dacl.is_null() {
        return Ok(AclInfo {
            scheme: AclScheme::Windows,
            mode: None,
            entries: Vec::new(),
        });
    }

    let mut size_info = ACL_SIZE_INFORMATION::default();
    let info_len = u32::try_from(std::mem::size_of::<ACL_SIZE_INFORMATION>())
        .map_err(|_| AclError::limit_exceeded("ACL_SIZE_INFORMATION size overflow"))?;
    // SAFETY: `dacl` points into the valid security descriptor `sd` kept alive by `_sd_guard`.
    let ok = unsafe {
        GetAclInformation(
            dacl,
            (&raw mut size_info).cast::<c_void>(),
            info_len,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        // SAFETY: Reads thread-local Win32 last error.
        return Err(map_win32_error(unsafe { GetLastError() }));
    }

    let mut entries = Vec::with_capacity(usize::try_from(size_info.AceCount).unwrap_or(0));
    for idx in 0..size_info.AceCount {
        let mut ace_ptr: *mut c_void = ptr::null_mut();
        // SAFETY: `idx < size_info.AceCount` and `dacl` is valid for `_sd_guard`'s lifetime.
        let got = unsafe { GetAce(dacl, idx, &raw mut ace_ptr) };
        if got == 0 || ace_ptr.is_null() {
            // SAFETY: Reads thread-local Win32 last error.
            return Err(map_win32_error(unsafe { GetLastError() }));
        }
        // SAFETY: Every Win32 ACE begins with `ACE_HEADER`.
        let header = unsafe { *ace_ptr.cast::<ACE_HEADER>() };
        let ace_type = u32::from(header.AceType);
        if ace_type == ACCESS_ALLOWED_ACE_TYPE {
            // SAFETY: `AceType == ACCESS_ALLOWED_ACE_TYPE` guarantees `ACCESS_ALLOWED_ACE` layout.
            let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
            let sid = (&raw const ace.SidStart).cast::<c_void>().cast_mut();
            let principal = sid_to_string(sid)?;
            entries.push(entry_from_mask(principal, true, ace.Mask));
        } else if ace_type == ACCESS_DENIED_ACE_TYPE {
            // SAFETY: `AceType == ACCESS_DENIED_ACE_TYPE` guarantees `ACCESS_DENIED_ACE` layout.
            let ace = unsafe { &*ace_ptr.cast::<ACCESS_DENIED_ACE>() };
            let sid = (&raw const ace.SidStart).cast::<c_void>().cast_mut();
            let principal = sid_to_string(sid)?;
            entries.push(entry_from_mask(principal, false, ace.Mask));
        }
    }

    Ok(AclInfo {
        scheme: AclScheme::Windows,
        mode: None,
        entries,
    })
}

#[allow(unsafe_code)]
pub(crate) fn set_acl_windows(
    path: &Path,
    entries: &[AclEntry],
    opts: SetAclOptions,
) -> Result<(), AclError> {
    validate_path(path)?;
    if opts.scheme == Some(AclScheme::Posix) {
        return Err(AclError::unsupported(
            "POSIX ACLs are not supported on Windows",
        ));
    }

    let target = if opts.follow_symlinks {
        std::borrow::Cow::Borrowed(path)
    } else {
        let norm = normalize_no_follow_path(path)?;
        let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) {
            return Err(AclError::symlink_refused(
                "refusing to set Windows DACL on symbolic link",
            ));
        }
        norm
    };

    let combined: Vec<AclEntry> = if opts.replace {
        entries.to_vec()
    } else {
        let mut current = get_acl_windows(target.as_ref(), opts.follow_symlinks)?.entries;
        for incoming in entries {
            if let Some(slot) = current
                .iter_mut()
                .find(|e| e.principal == incoming.principal && e.allow == incoming.allow)
            {
                *slot = incoming.clone();
            } else {
                current.push(incoming.clone());
            }
        }
        current
    };

    struct ParsedSid {
        guard: LocalFreeGuard,
        sid: PSID,
        allow: bool,
        mask: u32,
        ace_size: usize,
    }

    let mut sids = Vec::with_capacity(combined.len());
    let mut acl_bytes = std::mem::size_of::<ACL>();

    for entry in &combined {
        if entry.principal.is_empty() || entry.principal.contains('\0') {
            return Err(AclError::invalid_argument(
                "Windows ACL principal SID must be non-empty and free of NUL bytes",
            ));
        }
        let wide_sid = str_to_wide_z(&entry.principal);
        let mut sid: PSID = ptr::null_mut();
        // SAFETY: `wide_sid` is NUL-terminated UTF-16; `ConvertStringSidToSidW`
        // writes a `LocalAlloc`-allocated SID into `sid`.
        let ok = unsafe { ConvertStringSidToSidW(wide_sid.as_ptr(), &raw mut sid) };
        if ok == 0 || sid.is_null() {
            return Err(AclError::invalid_argument(
                "invalid Windows SID string in ACL entry",
            ));
        }
        let guard = LocalFreeGuard(sid);
        // SAFETY: `sid` was returned by `ConvertStringSidToSidW` and is valid until `guard` drops.
        let sid_len = usize::try_from(unsafe { GetLengthSid(sid) })
            .map_err(|_| AclError::limit_exceeded("Windows SID length overflow"))?;
        let base_ace = std::mem::size_of::<ACCESS_ALLOWED_ACE>() - std::mem::size_of::<u32>();
        let ace_size = base_ace
            .checked_add(sid_len)
            .ok_or_else(|| AclError::limit_exceeded("Windows ACE size overflow"))?;
        acl_bytes = acl_bytes
            .checked_add(ace_size)
            .ok_or_else(|| AclError::limit_exceeded("Windows DACL size overflow"))?;
        if acl_bytes > MAX_WINDOWS_ACL_BYTES {
            return Err(AclError::limit_exceeded(
                "Windows DACL exceeds 64 KiB maximum size",
            ));
        }
        sids.push(ParsedSid {
            guard,
            sid,
            allow: entry.allow,
            mask: mask_from_entry(entry),
            ace_size,
        });
    }

    // Align ACL size up to a 4-byte (`u32`) boundary.
    let word_count = acl_bytes.div_ceil(std::mem::size_of::<u32>());
    let aligned_bytes = word_count * std::mem::size_of::<u32>();
    let acl_len_u32 = u32::try_from(aligned_bytes)
        .map_err(|_| AclError::limit_exceeded("Windows DACL exceeds u32 length"))?;
    let mut acl_buf = vec![0u32; word_count];
    let acl_ptr = acl_buf.as_mut_ptr().cast::<ACL>();

    // SAFETY: `acl_ptr` points to a 4-byte-aligned mutable buffer of `acl_len_u32` bytes.
    let init_ok = unsafe { InitializeAcl(acl_ptr, acl_len_u32, ACL_REVISION) };
    if init_ok == 0 {
        // SAFETY: Reads thread-local Win32 last error.
        return Err(map_win32_error(unsafe { GetLastError() }));
    }

    for item in &sids {
        let _keep_alive = &item.guard;
        let _ = item.ace_size;
        // SAFETY: `acl_ptr` was initialized by `InitializeAcl` with sufficient
        // space for all ACEs, and `item.sid` is a valid SID owned by `item.guard`.
        let added = unsafe {
            if item.allow {
                AddAccessAllowedAce(acl_ptr, ACL_REVISION, item.mask, item.sid)
            } else {
                AddAccessDeniedAce(acl_ptr, ACL_REVISION, item.mask, item.sid)
            }
        };
        if added == 0 {
            // SAFETY: Reads thread-local Win32 last error.
            return Err(map_win32_error(unsafe { GetLastError() }));
        }
    }

    let wide_path = to_wide_z(target.as_ref());
    // SAFETY: `wide_path` is NUL-terminated UTF-16 and `acl_ptr` is a valid initialized `ACL`.
    let rc = unsafe {
        SetNamedSecurityInfoW(
            wide_path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl_ptr,
            ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(map_win32_error(rc));
    }

    Ok(())
}
