//! POSIX mode ACL synthesis and Linux `system.posix_acl_access` v2 codec.

use std::collections::BTreeSet;

use crate::fs::acl::error::AclError;
use crate::fs::acl::{AclEntry, AclPrincipal};

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::Path;

#[cfg(target_os = "linux")]
use crate::fs::acl::error::AclErrorCode;
#[cfg(unix)]
use crate::fs::acl::error::map_io_error;
#[cfg(target_os = "linux")]
use crate::fs::acl::xattr::get_xattr;
#[cfg(unix)]
use crate::fs::acl::{
    AclInfo, AclScheme, SetAclOptions, get_mode, is_symlink_or_reparse, normalize_no_follow_path,
    validate_path,
};

use crate::fs::acl::xattr::MAX_XATTR_SIZE;

/// Linux `system.posix_acl_access` extended attribute name.
#[cfg(target_os = "linux")]
pub(crate) const POSIX_ACL_ACCESS_XATTR: &str = "system.posix_acl_access";

const POSIX_ACL_XATTR_VERSION: u32 = 0x0002;
const POSIX_ACL_HEADER_LEN: usize = 4;
const POSIX_ACL_ENTRY_LEN: usize = 8;
const ACL_UNDEFINED_ID: u32 = u32::MAX;

const ACL_USER_OBJ: u16 = 0x0001;
const ACL_USER: u16 = 0x0002;
const ACL_GROUP_OBJ: u16 = 0x0004;
const ACL_GROUP: u16 = 0x0008;
const ACL_MASK: u16 = 0x0010;
const ACL_OTHER: u16 = 0x0020;

const ACL_READ: u16 = 0x0004;
const ACL_WRITE: u16 = 0x0002;
const ACL_EXECUTE: u16 = 0x0001;

fn entry_from_bits(principal: String, perm: u16) -> AclEntry {
    AclEntry {
        principal,
        allow: true,
        read: (perm & ACL_READ) != 0,
        write: (perm & ACL_WRITE) != 0,
        execute: (perm & ACL_EXECUTE) != 0,
        raw_mask: Some(u32::from(perm)),
    }
}

fn bits_from_entry(entry: &AclEntry) -> u16 {
    let mut bits = 0u16;
    if entry.read {
        bits |= ACL_READ;
    }
    if entry.write {
        bits |= ACL_WRITE;
    }
    if entry.execute {
        bits |= ACL_EXECUTE;
    }
    bits
}

/// Parses a Linux `system.posix_acl_access` v2 little-endian binary payload
/// into [`AclEntry`] values.
///
/// Validates header version (`0x0002`), alignment, size bounds, known `e_tag`
/// values, permission bit range (`0..=7`), and uniqueness of principals.
pub fn parse_posix_acl_xattr(bytes: &[u8]) -> Result<Vec<AclEntry>, AclError> {
    if bytes.len() > MAX_XATTR_SIZE {
        return Err(AclError::limit_exceeded(
            "POSIX ACL xattr payload exceeds 64 KiB limit",
        ));
    }
    if bytes.len() < POSIX_ACL_HEADER_LEN
        || !(bytes.len() - POSIX_ACL_HEADER_LEN).is_multiple_of(POSIX_ACL_ENTRY_LEN)
    {
        return Err(AclError::invalid_argument(
            "invalid POSIX ACL xattr payload length",
        ));
    }

    let version = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if version != POSIX_ACL_XATTR_VERSION {
        return Err(AclError::unsupported("unsupported POSIX ACL xattr version"));
    }

    let mut entries =
        Vec::with_capacity((bytes.len() - POSIX_ACL_HEADER_LEN) / POSIX_ACL_ENTRY_LEN);
    let mut seen = BTreeSet::new();

    let (chunks, _) = bytes[POSIX_ACL_HEADER_LEN..].as_chunks::<POSIX_ACL_ENTRY_LEN>();
    for chunk in chunks {
        let tag = u16::from_le_bytes([chunk[0], chunk[1]]);
        let perm = u16::from_le_bytes([chunk[2], chunk[3]]);
        let id = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);

        if perm > 0o7 {
            return Err(AclError::invalid_argument(
                "invalid POSIX ACL entry permission bits",
            ));
        }

        if matches!(tag, ACL_USER | ACL_GROUP) && id == ACL_UNDEFINED_ID {
            return Err(AclError::invalid_argument(
                "named POSIX ACL entry must not use ACL_UNDEFINED_ID",
            ));
        }
        let principal = match tag {
            ACL_USER_OBJ => "owner".to_owned(),
            ACL_USER => format!("user:{id}"),
            ACL_GROUP_OBJ => "group".to_owned(),
            ACL_GROUP => format!("group:{id}"),
            ACL_MASK => "mask".to_owned(),
            ACL_OTHER => "other".to_owned(),
            _ => {
                return Err(AclError::invalid_argument("unknown POSIX ACL entry tag"));
            }
        };

        if !seen.insert(principal.clone()) {
            return Err(AclError::invalid_argument(
                "duplicate principal in POSIX ACL xattr payload",
            ));
        }

        entries.push(entry_from_bits(principal, perm));
    }

    let mut has_owner = false;
    let mut has_group = false;
    let mut has_other = false;
    let mut has_mask = false;
    let mut has_named = false;
    for entry in &entries {
        match entry.principal.as_str() {
            "owner" => has_owner = true,
            "group" => has_group = true,
            "other" => has_other = true,
            "mask" => has_mask = true,
            principal if principal.starts_with("user:") || principal.starts_with("group:") => {
                has_named = true;
            }
            _ => {}
        }
    }
    if !has_owner || !has_group || !has_other {
        return Err(AclError::invalid_argument(
            "POSIX ACL must include owner, group, and other entries",
        ));
    }
    if has_named && !has_mask {
        return Err(AclError::invalid_argument(
            "POSIX ACL with named user or group entries must include a mask",
        ));
    }

    Ok(entries)
}

/// Encodes POSIX [`AclEntry`] values into Linux `system.posix_acl_access` v2
/// little-endian binary format.
///
/// Rejects deny entries (`allow: false`) with
/// [`AclErrorCode::Unsupported`](crate::fs::acl::AclErrorCode::Unsupported),
/// validates principals and uniqueness, synthesizes a `mask` entry if extended
/// `user:<uid>`/`group:<gid>` entries are present without an explicit `mask`,
/// and emits entries in canonical kernel `(e_tag, e_id)` order.
pub fn encode_posix_acl_xattr(entries: &[AclEntry]) -> Result<Vec<u8>, AclError> {
    let mut owner_perm: Option<u16> = None;
    let mut group_perm: Option<u16> = None;
    let mut other_perm: Option<u16> = None;
    let mut mask_perm: Option<u16> = None;
    let mut users: Vec<(u32, u16)> = Vec::new();
    let mut groups: Vec<(u32, u16)> = Vec::new();
    let mut seen_users = BTreeSet::new();
    let mut seen_groups = BTreeSet::new();

    for entry in entries {
        if !entry.allow {
            return Err(AclError::unsupported(
                "POSIX ACLs do not support deny entries",
            ));
        }
        let perm = bits_from_entry(entry);
        match AclPrincipal::parse_posix(&entry.principal)? {
            AclPrincipal::Owner => {
                if owner_perm.replace(perm).is_some() {
                    return Err(AclError::invalid_argument("duplicate 'owner' ACL entry"));
                }
            }
            AclPrincipal::Group => {
                if group_perm.replace(perm).is_some() {
                    return Err(AclError::invalid_argument("duplicate 'group' ACL entry"));
                }
            }
            AclPrincipal::Other => {
                if other_perm.replace(perm).is_some() {
                    return Err(AclError::invalid_argument("duplicate 'other' ACL entry"));
                }
            }
            AclPrincipal::Mask => {
                if mask_perm.replace(perm).is_some() {
                    return Err(AclError::invalid_argument("duplicate 'mask' ACL entry"));
                }
            }
            AclPrincipal::User(uid) => {
                if !seen_users.insert(uid) {
                    return Err(AclError::invalid_argument("duplicate named user ACL entry"));
                }
                users.push((uid, perm));
            }
            AclPrincipal::NamedGroup(gid) => {
                if !seen_groups.insert(gid) {
                    return Err(AclError::invalid_argument(
                        "duplicate named group ACL entry",
                    ));
                }
                groups.push((gid, perm));
            }
            AclPrincipal::Sid(_) => {
                return Err(AclError::invalid_argument(
                    "Windows SID principal is not valid for POSIX ACLs",
                ));
            }
        }
    }

    let owner = owner_perm
        .ok_or_else(|| AclError::invalid_argument("POSIX ACL requires an 'owner' entry"))?;
    let group = group_perm
        .ok_or_else(|| AclError::invalid_argument("POSIX ACL requires a 'group' entry"))?;
    let other = other_perm
        .ok_or_else(|| AclError::invalid_argument("POSIX ACL requires an 'other' entry"))?;

    users.sort_unstable_by_key(|&(uid, _)| uid);
    groups.sort_unstable_by_key(|&(gid, _)| gid);

    let has_named = !users.is_empty() || !groups.is_empty();
    let effective_mask = if has_named && mask_perm.is_none() {
        let mut mask = group;
        for &(_, perm) in &users {
            mask |= perm;
        }
        for &(_, perm) in &groups {
            mask |= perm;
        }
        Some(mask)
    } else {
        mask_perm
    };

    let count = 3 + users.len() + groups.len() + usize::from(effective_mask.is_some());
    let total_len = POSIX_ACL_HEADER_LEN + count * POSIX_ACL_ENTRY_LEN;
    if total_len > MAX_XATTR_SIZE {
        return Err(AclError::limit_exceeded(
            "encoded POSIX ACL exceeds 64 KiB xattr limit",
        ));
    }

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&POSIX_ACL_XATTR_VERSION.to_le_bytes());

    let push_entry = |buf: &mut Vec<u8>, tag: u16, perm: u16, id: u32| {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&perm.to_le_bytes());
        buf.extend_from_slice(&id.to_le_bytes());
    };

    push_entry(&mut out, ACL_USER_OBJ, owner, ACL_UNDEFINED_ID);
    for (uid, perm) in users {
        push_entry(&mut out, ACL_USER, perm, uid);
    }
    push_entry(&mut out, ACL_GROUP_OBJ, group, ACL_UNDEFINED_ID);
    for (gid, perm) in groups {
        push_entry(&mut out, ACL_GROUP, perm, gid);
    }
    if let Some(mask) = effective_mask {
        push_entry(&mut out, ACL_MASK, mask, ACL_UNDEFINED_ID);
    }
    push_entry(&mut out, ACL_OTHER, other, ACL_UNDEFINED_ID);

    Ok(out)
}

#[cfg(unix)]
pub(crate) fn mode_entries_from_permissions(permissions: u32) -> Vec<AclEntry> {
    let owner = u16::try_from((permissions >> 6) & 0o7).unwrap_or(0);
    let group = u16::try_from((permissions >> 3) & 0o7).unwrap_or(0);
    let other = u16::try_from(permissions & 0o7).unwrap_or(0);
    vec![
        entry_from_bits("owner".to_owned(), owner),
        entry_from_bits("group".to_owned(), group),
        entry_from_bits("other".to_owned(), other),
    ]
}

#[cfg(unix)]
pub(crate) fn get_acl_unix(path: &Path, follow_symlinks: bool) -> Result<AclInfo, AclError> {
    let mode_info = get_mode(path, follow_symlinks)?;

    // Symlinks cannot carry POSIX.1e ACLs; return the symlink mode entries directly.
    if !follow_symlinks {
        let norm = normalize_no_follow_path(path)?;
        let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) {
            return Ok(AclInfo {
                scheme: AclScheme::Posix,
                mode: Some(mode_info.permissions),
                entries: mode_entries_from_permissions(mode_info.permissions),
            });
        }
    }

    #[cfg(target_os = "linux")]
    let entries = match get_xattr(path, POSIX_ACL_ACCESS_XATTR, follow_symlinks) {
        Ok(Some(raw)) => parse_posix_acl_xattr(&raw)?,
        Ok(None) => mode_entries_from_permissions(mode_info.permissions),
        Err(err) if err.code() == AclErrorCode::Unsupported => {
            mode_entries_from_permissions(mode_info.permissions)
        }
        Err(err) => return Err(err),
    };

    #[cfg(not(target_os = "linux"))]
    let entries = mode_entries_from_permissions(mode_info.permissions);

    Ok(AclInfo {
        scheme: AclScheme::Posix,
        mode: Some(mode_info.permissions),
        entries,
    })
}

#[cfg(unix)]
pub(crate) fn set_acl_unix(
    path: &Path,
    entries: &[AclEntry],
    opts: SetAclOptions,
) -> Result<(), AclError> {
    validate_path(path)?;
    if opts.scheme == Some(AclScheme::Windows) {
        return Err(AclError::unsupported(
            "Windows DACLs are not supported on this platform",
        ));
    }

    let target = if opts.follow_symlinks {
        std::borrow::Cow::Borrowed(path)
    } else {
        let norm = normalize_no_follow_path(path)?;
        let meta = fs::symlink_metadata(norm.as_ref()).map_err(map_io_error)?;
        if is_symlink_or_reparse(&meta) {
            return Err(AclError::symlink_refused(
                "refusing to set ACL on symbolic link",
            ));
        }
        norm
    };

    if opts.replace && entries.is_empty() {
        return Err(AclError::invalid_argument(
            "POSIX ACL requires at least one entry when replace is true",
        ));
    }

    // Validate all caller-supplied entries up front before merging or mutating.
    let mut seen_input = BTreeSet::new();
    for entry in entries {
        if !entry.allow {
            return Err(AclError::unsupported(
                "POSIX ACLs do not support deny entries",
            ));
        }
        let parsed = AclPrincipal::parse_posix(&entry.principal)?;
        if !seen_input.insert(parsed.canonical_string()) {
            return Err(AclError::invalid_argument(
                "duplicate principal in ACL entries",
            ));
        }
    }

    let pinned = open_acl_fd(target.as_ref(), opts.follow_symlinks)?;
    let current_mode = pinned_mode(&pinned)?;
    let special_bits = current_mode & 0o7000;

    let merged: Vec<AclEntry> = if opts.replace {
        entries.to_vec()
    } else {
        let current = acl_from_fd(&pinned, current_mode)?;
        let mut combined = current.entries;
        for incoming in entries {
            let canonical = AclPrincipal::parse_posix(&incoming.principal)?.canonical_string();
            let normalized = AclEntry {
                principal: canonical.clone(),
                allow: true,
                read: incoming.read,
                write: incoming.write,
                execute: incoming.execute,
                raw_mask: None,
            };
            if let Some(slot) = combined.iter_mut().find(|e| e.principal == canonical) {
                *slot = normalized;
            } else {
                combined.push(normalized);
            }
        }
        combined
    };

    // FS-07: a replacing ACL must name all three base classes. Seeding omitted
    // classes with zero silently zeroes owner/group/other (a lockout footgun).
    if opts.replace {
        let mut has = [false; 3];
        for entry in &merged {
            match AclPrincipal::parse_posix(&entry.principal)? {
                AclPrincipal::Owner => has[0] = true,
                AclPrincipal::Group => has[1] = true,
                AclPrincipal::Other => has[2] = true,
                _ => {}
            }
        }
        if !has.iter().all(|v| *v) {
            return Err(AclError::invalid_argument(
                "replace ACL entries must include owner, group and other principals",
            ));
        }
    }

    let mut owner_bits: u32 = 0;
    let mut group_bits: u32 = 0;
    let mut other_bits: u32 = 0;
    let mut has_extended = false;

    for entry in &merged {
        let perm = u32::from(bits_from_entry(entry));
        match AclPrincipal::parse_posix(&entry.principal)? {
            AclPrincipal::Owner => owner_bits = perm,
            AclPrincipal::Group => group_bits = perm,
            AclPrincipal::Other => other_bits = perm,
            AclPrincipal::Mask | AclPrincipal::User(_) | AclPrincipal::NamedGroup(_) => {
                has_extended = true;
            }
            AclPrincipal::Sid(_) => {
                return Err(AclError::invalid_argument(
                    "Windows SID principal is not valid for POSIX ACLs",
                ));
            }
        }
    }

    if !has_extended {
        let new_mode = special_bits | (owner_bits << 6) | (group_bits << 3) | other_bits;
        #[cfg(target_os = "linux")]
        if opts.replace {
            return commit_mode_on_fd(&pinned, new_mode, true);
        }
        return commit_mode_on_fd(&pinned, new_mode, false);
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = special_bits;
        Err(AclError::unsupported(
            "extended POSIX ACL entries are only supported on Linux",
        ))
    }

    #[cfg(target_os = "linux")]
    {
        // Ensure base classes exist in `merged` (defaulting omitted ones to 0 when `replace == true`).
        let mut complete = Vec::with_capacity(merged.len() + 3);
        let mut has_owner = false;
        let mut has_group = false;
        let mut has_other = false;
        for entry in &merged {
            match AclPrincipal::parse_posix(&entry.principal)? {
                AclPrincipal::Owner => has_owner = true,
                AclPrincipal::Group => has_group = true,
                AclPrincipal::Other => has_other = true,
                _ => {}
            }
            complete.push(entry.clone());
        }
        if !has_owner {
            complete.push(entry_from_bits("owner".to_owned(), 0));
        }
        if !has_group {
            complete.push(entry_from_bits("group".to_owned(), 0));
        }
        if !has_other {
            complete.push(entry_from_bits("other".to_owned(), 0));
        }

        let encoded = encode_posix_acl_xattr(&complete)?;
        fset_xattr(&pinned, &encoded)?;
        if special_bits != 0 {
            let updated = pinned_mode(&pinned)?;
            commit_mode_on_fd(&pinned, special_bits | (updated & 0o777), false)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
struct PinnedAcl {
    file: fs::File,
}

#[cfg(unix)]
fn open_acl_fd(path: &Path, follow_symlinks: bool) -> Result<PinnedAcl, AclError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    validate_path(path)?;
    let mut open_opts = fs::OpenOptions::new();
    let flags =
        libc::O_CLOEXEC | libc::O_NONBLOCK | if follow_symlinks { 0 } else { libc::O_NOFOLLOW };
    open_opts.read(true).custom_flags(flags);
    let file = match open_opts.open(path) {
        Ok(file) => file,
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
            return Err(AclError::symlink_refused(
                "refusing to set ACL through a symbolic link",
            ));
        }
        Err(err) => return Err(map_io_error(err)),
    };
    let meta = file.metadata().map_err(map_io_error)?;
    if is_symlink_or_reparse(&meta) || !(meta.is_file() || meta.is_dir()) {
        return Err(AclError::unsupported(
            "ACL replacement requires a regular file or directory",
        ));
    }
    Ok(PinnedAcl { file })
}

#[cfg(unix)]
fn pinned_mode(pinned: &PinnedAcl) -> Result<u32, AclError> {
    use std::os::unix::fs::MetadataExt as _;
    Ok(pinned.file.metadata().map_err(map_io_error)?.mode() & 0o7777)
}

#[cfg(unix)]
fn acl_from_fd(pinned: &PinnedAcl, mode: u32) -> Result<AclInfo, AclError> {
    #[cfg(target_os = "linux")]
    let entries = match fget_xattr(pinned)? {
        Some(raw) => parse_posix_acl_xattr(&raw)?,
        None => mode_entries_from_permissions(mode),
    };
    #[cfg(not(target_os = "linux"))]
    let entries = {
        let _ = pinned;
        mode_entries_from_permissions(mode)
    };
    Ok(AclInfo {
        scheme: AclScheme::Posix,
        mode: Some(mode),
        entries,
    })
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn commit_mode_on_fd(pinned: &PinnedAcl, mode: u32, remove_extended: bool) -> Result<(), AclError> {
    use std::os::fd::AsRawFd;
    let fd = pinned.file.as_raw_fd();
    if remove_extended {
        // Probe the pinned fd before any mode change. Unsupported xattrs must
        // fail here, and a missing ACL xattr must not require fremovexattr.
        #[cfg(target_os = "linux")]
        let has_extended = match fget_xattr(pinned) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(err) => return Err(err),
        };
        #[cfg(not(target_os = "linux"))]
        let has_extended = false;
        if has_extended {
            let restrictive = mode & !0o070;
            if unsafe { libc::fchmod(fd, restrictive as libc::mode_t) } != 0 {
                return Err(map_io_error(std::io::Error::last_os_error()));
            }
            #[cfg(target_os = "linux")]
            {
                let name =
                    std::ffi::CString::new(POSIX_ACL_ACCESS_XATTR).expect("static xattr name");
                let removed = unsafe { libc::fremovexattr(fd, name.as_ptr()) };
                if removed != 0 {
                    let err = std::io::Error::last_os_error();
                    if err.raw_os_error() != Some(libc::ENODATA) {
                        return Err(map_io_error(err));
                    }
                }
            }
        }
    }
    if unsafe { libc::fchmod(fd, mode as libc::mode_t) } != 0 {
        return Err(map_io_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn fget_xattr(pinned: &PinnedAcl) -> Result<Option<Vec<u8>>, AclError> {
    use std::os::fd::AsRawFd;
    let name = std::ffi::CString::new(POSIX_ACL_ACCESS_XATTR).expect("static xattr name");
    let fd = pinned.file.as_raw_fd();
    let mut size = unsafe { libc::fgetxattr(fd, name.as_ptr(), std::ptr::null_mut(), 0) };
    if size < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENODATA) {
            return Ok(None);
        }
        return Err(map_io_error(err));
    }
    if size as usize > MAX_XATTR_SIZE {
        return Err(AclError::limit_exceeded(
            "extended attribute value exceeds 64 KiB limit",
        ));
    }
    let mut buf = vec![0u8; size as usize];
    size = unsafe { libc::fgetxattr(fd, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if size < 0 {
        return Err(map_io_error(std::io::Error::last_os_error()));
    }
    buf.truncate(size as usize);
    Ok(Some(buf))
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn fset_xattr(pinned: &PinnedAcl, value: &[u8]) -> Result<(), AclError> {
    use std::os::fd::AsRawFd;
    if value.len() > MAX_XATTR_SIZE {
        return Err(AclError::limit_exceeded(
            "extended attribute value exceeds 64 KiB limit",
        ));
    }
    let name = std::ffi::CString::new(POSIX_ACL_ACCESS_XATTR).expect("static xattr name");
    let rc = unsafe {
        libc::fsetxattr(
            pinned.file.as_raw_fd(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(map_io_error(std::io::Error::last_os_error()))
    }
}
