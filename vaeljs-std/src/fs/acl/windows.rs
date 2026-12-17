//! Windows DACL inspection and modification via Win32 Security APIs.
//!
//! All `unsafe` FFI calls are confined to this module with explicit RAII
//! cleanup (`LocalFree`) and `// SAFETY:` invariants.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    GetLastError, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, GetSecurityInfo, SE_FILE_OBJECT,
    SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION,
    AclSizeInformation, AddAccessAllowedAce, AddAccessDeniedAce, DACL_SECURITY_INFORMATION, GetAce,
    GetAclInformation, GetLengthSid, INHERITED_ACE, InitializeAcl, IsValidSid,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    OPEN_EXISTING, READ_CONTROL, SetFileInformationByHandle, WRITE_DAC,
};
use windows_sys::Win32::System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE};

use crate::fs::acl::error::AclError;
use crate::fs::acl::{
    AclEntry, AclInfo, AclScheme, SetAclOptions, canonical_windows_ace_partition,
    decode_windows_access_mask, normalize_no_follow_path, validate_path,
};

/// Win32 `ACL.AclSize` is a `u16` aligned to 4 bytes (`65_532` max aligned size).
const MAX_WINDOWS_ACL_BYTES: usize = 65_532;

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an owned Win32 handle opened via `CreateFileW`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[allow(unsafe_code)]
fn open_security_handle(
    path: &Path,
    desired_access: u32,
    follow_symlinks: bool,
) -> Result<HandleGuard, AclError> {
    let target = if follow_symlinks {
        std::borrow::Cow::Borrowed(path)
    } else {
        normalize_no_follow_path(path)?
    };
    let wide = to_wide_z(target.as_ref());
    let flags = FILE_FLAG_BACKUP_SEMANTICS
        | if follow_symlinks {
            0
        } else {
            FILE_FLAG_OPEN_REPARSE_POINT
        };
    let access = if follow_symlinks {
        desired_access
    } else {
        // `GetFileInformationByHandle` requires `FILE_READ_ATTRIBUTES` (`0x0080`).
        desired_access | FILE_READ_ATTRIBUTES
    };
    // SAFETY: `wide` is NUL-terminated UTF-16; handle is immediately wrapped in `HandleGuard`.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        // SAFETY: Reads thread-local Win32 last error from `CreateFileW`.
        return Err(map_win32_error(unsafe { GetLastError() }));
    }
    let guard = HandleGuard(handle);
    if !follow_symlinks {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `guard.0` is a valid open file/directory handle and `info` is valid writable memory.
        let ok = unsafe { GetFileInformationByHandle(guard.0, &raw mut info) };
        if ok == 0 {
            // SAFETY: Reads thread-local Win32 last error from `GetFileInformationByHandle`.
            return Err(map_win32_error(unsafe { GetLastError() }));
        }
        if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(AclError::symlink_refused(
                "refusing to access Windows DACL through symbolic link or reparse point",
            ));
        }
    }
    Ok(guard)
}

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

/// Set the read-only attribute on one no-follow handle.
///
/// The reparse check and the attribute write share that handle, so a pathname
/// swap cannot retarget the mode change.
#[allow(unsafe_code)]
pub(crate) fn set_readonly_nofollow(path: &Path, readonly: bool) -> Result<(), AclError> {
    let handle = open_security_handle(path, FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES, false)?;
    let mut info = FILE_BASIC_INFO {
        CreationTime: 0,
        LastAccessTime: 0,
        LastWriteTime: 0,
        ChangeTime: 0,
        FileAttributes: 0,
    };
    // SAFETY: `handle` is open and `info` is a writable FILE_BASIC_INFO.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle.0,
            FileBasicInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if ok == 0 {
        // SAFETY: reads the Win32 error set by GetFileInformationByHandleEx.
        return Err(map_win32_error(unsafe { GetLastError() }));
    }
    if (info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(AclError::symlink_refused(
            "refusing to set mode through a reparse point",
        ));
    }
    if readonly {
        info.FileAttributes |= FILE_ATTRIBUTE_READONLY;
    } else {
        info.FileAttributes &= !FILE_ATTRIBUTE_READONLY;
    }
    // A zero attribute word is ignored by FileBasicInfo, so the read-only bit
    // would survive. FILE_ATTRIBUTE_NORMAL is the documented empty mask.
    if info.FileAttributes == 0 {
        info.FileAttributes = FILE_ATTRIBUTE_NORMAL;
    }
    // SAFETY: same handle, and `info` remains a valid FILE_BASIC_INFO.
    let set = unsafe {
        SetFileInformationByHandle(
            handle.0,
            FileBasicInfo,
            (&raw const info).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if set == 0 {
        // SAFETY: reads the Win32 error set by SetFileInformationByHandle.
        return Err(map_win32_error(unsafe { GetLastError() }));
    }
    Ok(())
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
    let (read, write, execute) = decode_windows_access_mask(mask);
    AclEntry {
        principal,
        allow,
        read,
        write,
        execute,
        raw_mask: Some(mask),
    }
}

struct WindowsAce {
    entry: AclEntry,
    inherited: bool,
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
fn read_dacl_from_handle(handle: HANDLE) -> Result<Vec<WindowsAce>, AclError> {
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();

    // SAFETY: `handle` is an open file/dir handle with `READ_CONTROL`; `dacl` and `sd`
    // receive output pointers where `sd` must be freed via `LocalFree`.
    let rc = unsafe {
        GetSecurityInfo(
            handle,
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
        return Ok(Vec::new());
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

    let mut aces = Vec::with_capacity(usize::try_from(size_info.AceCount).unwrap_or(0));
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
        let inherited = (u32::from(header.AceFlags) & INHERITED_ACE) != 0;
        let ace_type = u32::from(header.AceType);
        if ace_type == ACCESS_ALLOWED_ACE_TYPE {
            if usize::from(header.AceSize) < core::mem::size_of::<ACCESS_ALLOWED_ACE>() {
                return Err(AclError::io("truncated Windows ACE in DACL", None));
            }
            // SAFETY: `AceType == ACCESS_ALLOWED_ACE_TYPE` and `AceSize >= size_of::<ACCESS_ALLOWED_ACE>()`
            // guarantee a valid `ACCESS_ALLOWED_ACE` header, `Mask`, and trailing variable-length SID
            // starting at `SidStart` within the Win32-allocated ACE.
            let (mask, sid) = unsafe {
                let ace = ace_ptr.cast::<ACCESS_ALLOWED_ACE>();
                let mask = (&raw const (*ace).Mask).read();
                let sid = ace_ptr
                    .cast::<u8>()
                    .add(core::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart))
                    .cast::<c_void>();
                (mask, sid)
            };
            let principal = sid_to_string(sid)?;
            aces.push(WindowsAce {
                entry: entry_from_mask(principal, true, mask),
                inherited,
            });
        } else if ace_type == ACCESS_DENIED_ACE_TYPE {
            if usize::from(header.AceSize) < core::mem::size_of::<ACCESS_DENIED_ACE>() {
                return Err(AclError::io("truncated Windows ACE in DACL", None));
            }
            // SAFETY: `AceType == ACCESS_DENIED_ACE_TYPE` and `AceSize >= size_of::<ACCESS_DENIED_ACE>()`
            // guarantee a valid `ACCESS_DENIED_ACE` header, `Mask`, and trailing variable-length SID
            // starting at `SidStart` within the Win32-allocated ACE.
            let (mask, sid) = unsafe {
                let ace = ace_ptr.cast::<ACCESS_DENIED_ACE>();
                let mask = (&raw const (*ace).Mask).read();
                let sid = ace_ptr
                    .cast::<u8>()
                    .add(core::mem::offset_of!(ACCESS_DENIED_ACE, SidStart))
                    .cast::<c_void>();
                (mask, sid)
            };
            let principal = sid_to_string(sid)?;
            aces.push(WindowsAce {
                entry: entry_from_mask(principal, false, mask),
                inherited,
            });
        }
    }

    Ok(aces)
}

#[allow(unsafe_code)]
pub(crate) fn get_acl_windows(path: &Path, follow_symlinks: bool) -> Result<AclInfo, AclError> {
    validate_path(path)?;
    let handle = open_security_handle(path, READ_CONTROL, follow_symlinks)?;
    let aces = read_dacl_from_handle(handle.0)?;
    Ok(AclInfo {
        scheme: AclScheme::Windows,
        mode: None,
        entries: aces.into_iter().map(|ace| ace.entry).collect(),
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

    // `SetSecurityInfo` with `PROTECTED_DACL_SECURITY_INFORMATION` internally queries the
    // existing security descriptor on `SE_FILE_OBJECT`, requiring `READ_CONTROL | WRITE_DAC`.
    let handle = open_security_handle(path, READ_CONTROL | WRITE_DAC, opts.follow_symlinks)?;

    let raw_combined: Vec<AclEntry> = if opts.replace {
        entries.to_vec()
    } else {
        // Keep only explicit (non-inherited) ACEs when rewriting the explicit DACL so
        // inherited ACEs are not promoted ahead of explicit deny ACEs.
        let mut current: Vec<AclEntry> = read_dacl_from_handle(handle.0)?
            .into_iter()
            .filter(|ace| !ace.inherited)
            .map(|ace| ace.entry)
            .collect();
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

    // Enforce canonical Windows NT DACL ordering: all explicit deny ACEs precede all allow ACEs.
    let combined = canonical_windows_ace_partition(raw_combined);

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

    let sec_info = if opts.replace {
        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION
    } else {
        DACL_SECURITY_INFORMATION
    };
    // SAFETY: `handle.0` is a valid file/directory handle opened with `READ_CONTROL | WRITE_DAC`
    // and `acl_ptr` is a valid initialized `ACL`.
    let rc = unsafe {
        SetSecurityInfo(
            handle.0,
            SE_FILE_OBJECT,
            sec_info,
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
