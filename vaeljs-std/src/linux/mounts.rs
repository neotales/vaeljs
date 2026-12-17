//! Pure-Rust bounded `/proc/self/mountinfo` parser and mount point lookup
//! (`vael:linux/mounts`).

use std::path::Path;

use super::LinuxError;

/// Maximum `/proc/self/mountinfo` file size read (`8 MiB`).
pub const MAX_MOUNTINFO_BYTES: usize = 8 * 1024 * 1024;

/// Maximum mount entries parsed in a single query.
pub const MAX_MOUNT_ENTRIES: usize = 16_384;

/// Maximum optional tagged fields (between the options field and the
/// `-` separator) accepted on a single mountinfo line. Fields are
/// streamed one at a time (never collected into a token vector up
/// front), so a pathological space-spam line fails fast instead of
/// allocating fat pointers proportional to the line length.
pub const MAX_OPTIONAL_FIELDS: usize = 128;

/// Maximum comma-separated options accepted in a mount-options or
/// super-options field on a single mountinfo line.
pub const MAX_MOUNT_OPTIONS: usize = 256;

/// Parsed entry from `/proc/self/mountinfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    /// Unique identifier of the mount.
    pub mount_id: u64,
    /// Parent mount identifier.
    pub parent_id: u64,
    /// Device major number.
    pub major: u32,
    /// Device minor number.
    pub minor: u32,
    /// Root path within the filesystem.
    pub root: String,
    /// Mount point path relative to the process root.
    pub mount_point: String,
    /// Per-mount options (e.g. `["rw", "relatime"]`).
    pub mount_options: Vec<String>,
    /// Optional tagged fields before `-` (e.g. `["shared:1"]`).
    pub optional_fields: Vec<String>,
    /// Filesystem type (e.g. `"ext4"`, `"tmpfs"`).
    pub fs_type: String,
    /// Mount source (e.g. `"/dev/sda1"`, `"tmpfs"`).
    pub source: String,
    /// Superblock options.
    pub super_options: Vec<String>,
}

/// Returns `true` when `/proc/self/mountinfo` is available on this Linux host.
#[must_use]
pub fn is_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new("/proc/self/mountinfo").exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Unescapes Linux `seq_escape` octal sequences (`\040`, `\011`, `\012`,
/// `\134`, etc.) in `/proc/self/mountinfo` fields.
#[must_use]
pub fn unescape_mountinfo_field(raw: &str) -> String {
    // Fast path: the overwhelmingly common case has no escapes at all.
    if !raw.as_bytes().contains(&b'\\') {
        return raw.to_owned();
    }
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
            && let (Some(d1), Some(d2), Some(d3)) = (
                octal_digit(bytes[i + 1]),
                octal_digit(bytes[i + 2]),
                octal_digit(bytes[i + 3]),
            )
            && let Some(val) = d1
                .checked_mul(64)
                .and_then(|v| v.checked_add(d2 * 8))
                .and_then(|v| v.checked_add(d3))
                .and_then(|v| u8::try_from(v).ok())
        {
            out.push(val);
            i += 4;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn octal_digit(b: u8) -> Option<u16> {
    match b {
        b'0'..=b'7' => Some((b - b'0') as u16),
        _ => None,
    }
}

/// Parses `/proc/self/mountinfo` text into a bounded list of [`MountInfo`]
/// records.
///
/// # Errors
///
/// Returns [`LinuxError::LimitExceeded`] if input or entry count exceeds
/// bounds, or [`LinuxError::InvalidFormat`] on malformed lines.
pub fn parse_mountinfo(text: &str) -> Result<Vec<MountInfo>, LinuxError> {
    if text.len() > MAX_MOUNTINFO_BYTES {
        return Err(LinuxError::LimitExceeded("mountinfo exceeds 8 MiB limit"));
    }
    let mut entries = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() {
            continue;
        }
        // Literal NUL bytes are never valid mountinfo; octal-decoded
        // `\000` NULs are rejected after unescaping below.
        if trimmed.contains('\0') {
            return Err(LinuxError::InvalidFormat(
                "mountinfo line contains NUL byte",
            ));
        }
        if entries.len() >= MAX_MOUNT_ENTRIES {
            return Err(LinuxError::LimitExceeded(
                "mountinfo entries exceeded limit",
            ));
        }

        // Kernel `show_mountinfo` separates fields with single spaces; do NOT
        // collapse empty tokens because `mount source` can be empty (`tmpfs  rw`).
        // Fields are streamed off the `split(' ')` iterator one at a
        // time — never collected into a `Vec<&str>` up front — so an
        // 8 MiB line of single-space tokens cannot allocate
        // amplification proportional to its length (per-field caps
        // below fail fast with LimitExceeded instead).
        let too_few = || LinuxError::InvalidFormat("mountinfo line has too few fields");
        let mut fields = trimmed.split(' ');
        let mount_id_tok = fields.next().ok_or_else(too_few)?;
        let parent_id_tok = fields.next().ok_or_else(too_few)?;
        let majmin_tok = fields.next().ok_or_else(too_few)?;
        let root_tok = fields.next().ok_or_else(too_few)?;
        let mount_point_tok = fields.next().ok_or_else(too_few)?;
        let mount_options_tok = fields.next().ok_or_else(too_few)?;

        let mount_id = mount_id_tok
            .parse::<u64>()
            .map_err(|_| LinuxError::InvalidFormat("invalid mount_id"))?;
        let parent_id = parent_id_tok
            .parse::<u64>()
            .map_err(|_| LinuxError::InvalidFormat("invalid parent_id"))?;
        let (maj_str, min_str) = majmin_tok
            .split_once(':')
            .ok_or(LinuxError::InvalidFormat("invalid major:minor field"))?;
        let major = maj_str
            .parse::<u32>()
            .map_err(|_| LinuxError::InvalidFormat("invalid major device"))?;
        let minor = min_str
            .parse::<u32>()
            .map_err(|_| LinuxError::InvalidFormat("invalid minor device"))?;

        let root = unescape_mountinfo_field(root_tok);
        let mount_point = unescape_mountinfo_field(mount_point_tok);
        if mount_point.is_empty() {
            return Err(LinuxError::InvalidFormat(
                "mountinfo line has empty mount_point",
            ));
        }
        // Options are split on literal commas first, then each option
        // is octal-unescaped (an escaped `\054` comma stays inside its
        // option). The option count is charged BEFORE each option is
        // unescaped/copied, so comma-spam fails fast.
        let mut mount_options: Vec<String> = Vec::new();
        for raw_opt in mount_options_tok.split(',') {
            if raw_opt.is_empty() {
                continue;
            }
            if mount_options.len() >= MAX_MOUNT_OPTIONS {
                return Err(LinuxError::LimitExceeded(
                    "mountinfo mount options exceeded limit",
                ));
            }
            mount_options.push(unescape_mountinfo_field(raw_opt));
        }
        // Optional fields until the `-` separator, streamed with a
        // hard per-line cap charged per raw token (including empties
        // from double spaces, which are then skipped like before).
        let mut optional_fields: Vec<String> = Vec::new();
        let mut dash_found = false;
        let mut optional_count = 0usize;
        for tok in fields.by_ref() {
            if tok == "-" {
                dash_found = true;
                break;
            }
            optional_count += 1;
            if optional_count > MAX_OPTIONAL_FIELDS {
                return Err(LinuxError::LimitExceeded(
                    "mountinfo optional fields exceeded limit",
                ));
            }
            if !tok.is_empty() {
                optional_fields.push(unescape_mountinfo_field(tok));
            }
        }
        if !dash_found {
            return Err(LinuxError::InvalidFormat(
                "mountinfo line missing '-' separator",
            ));
        }
        let fs_type_tok = fields.next().ok_or_else(too_few)?;
        let source_tok = fields.next().ok_or_else(too_few)?;
        let super_options_tok = fields.next().ok_or_else(too_few)?;
        let fs_type = unescape_mountinfo_field(fs_type_tok);
        let source = unescape_mountinfo_field(source_tok);
        let mut super_options: Vec<String> = Vec::new();
        for raw_opt in super_options_tok.split(',') {
            if raw_opt.is_empty() {
                continue;
            }
            if super_options.len() >= MAX_MOUNT_OPTIONS {
                return Err(LinuxError::LimitExceeded(
                    "mountinfo super options exceeded limit",
                ));
            }
            super_options.push(unescape_mountinfo_field(raw_opt));
        }

        // Reject octal-decoded NUL (`\000`) anywhere in the decoded
        // fields: a NUL-bearing path/option is never a real mount.
        let has_nul = root.contains('\0')
            || mount_point.contains('\0')
            || fs_type.contains('\0')
            || source.contains('\0')
            || mount_options.iter().any(|o| o.contains('\0'))
            || optional_fields.iter().any(|o| o.contains('\0'))
            || super_options.iter().any(|o| o.contains('\0'));
        if has_nul {
            return Err(LinuxError::InvalidFormat(
                "mountinfo field contains NUL byte",
            ));
        }

        // Validate every remaining field too, including any extra
        // trailing fields beyond the standard columns: an
        // octal-decoded NUL there is rejected (`InvalidFormat`,
        // consistent with every standard field) instead of being
        // silently ignored.
        // Trailing fields are streamed (never collected) and only
        // their decoded-NUL check is retained.
        for raw in fields {
            if unescape_mountinfo_field(raw).contains('\0') {
                return Err(LinuxError::InvalidFormat(
                    "mountinfo trailing field contains NUL byte",
                ));
            }
        }

        entries.push(MountInfo {
            mount_id,
            parent_id,
            major,
            minor,
            root,
            mount_point,
            mount_options,
            optional_fields,
            fs_type,
            source,
            super_options,
        });
    }
    Ok(entries)
}

/// Lists all active mounts from `/proc/self/mountinfo`.
///
/// # Errors
///
/// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets, or
/// [`LinuxError`] on read or parse failure.
pub fn list() -> Result<Vec<MountInfo>, LinuxError> {
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
    }
    #[cfg(target_os = "linux")]
    {
        use std::fs::File;
        use std::io::Read as _;

        let file = File::open("/proc/self/mountinfo").map_err(super::map_io_error)?;
        let mut buf = Vec::new();
        file.take((MAX_MOUNTINFO_BYTES as u64) + 1)
            .read_to_end(&mut buf)
            .map_err(super::map_io_error)?;
        if buf.len() > MAX_MOUNTINFO_BYTES {
            return Err(LinuxError::LimitExceeded("mountinfo exceeds 8 MiB limit"));
        }
        let text = String::from_utf8(buf)
            .map_err(|_| LinuxError::InvalidFormat("mountinfo is not valid UTF-8"))?;
        parse_mountinfo(&text)
    }
}

/// Resolves the mount entry containing `path` (longest matching mount point).
///
/// Pure helper operating on a pre-parsed slice of [`MountInfo`] entries for
/// unit testing alongside [`find_mount`].
#[must_use]
pub fn find_mount_in<'a>(entries: &'a [MountInfo], target: &Path) -> Option<&'a MountInfo> {
    let mut best: Option<&'a MountInfo> = None;
    let mut best_len = 0usize;
    for entry in entries {
        if entry.mount_point.is_empty() {
            continue;
        }
        let mp = Path::new(&entry.mount_point);
        if target.starts_with(mp) {
            let mp_len = entry.mount_point.len();
            if best.is_none() || mp_len >= best_len {
                best = Some(entry);
                best_len = mp_len;
            }
        }
    }
    best
}

/// Returns the `statx` mount id of `path` when the kernel reports
/// one (`STATX_MNT_ID`), matching the first field of its
/// `/proc/self/mountinfo` entry.
///
/// `Ok(None)` means statx is unavailable on this kernel/filesystem
/// (unsupported syscall/mask, or a NUL-bearing path) — the caller
/// still has the verified `st_dev` match. A real lookup failure
/// (e.g. the path raced away with `ENOENT`, or `EPERM`) is `Err`:
/// the caller must surface it (or map `NotFound` to `Ok(None)`),
/// never fall back to an unverified prefix guess.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn statx_mnt_id(path: &Path) -> Result<Option<u64>, LinuxError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;

    let Some(cpath) = CString::new(path.as_os_str().as_bytes()).ok() else {
        return Ok(None);
    };
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: `cpath` is NUL-terminated; `stx` is a valid out-param.
    let rc = unsafe {
        libc::statx(
            libc::AT_FDCWD,
            cpath.as_ptr(),
            0,
            libc::STATX_MNT_ID,
            &mut stx,
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            // Syscall/mask unsupported on this kernel: no mount id
            // exists to report; the `st_dev` match remains verified.
            Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::EOPNOTSUPP) => Ok(None),
            _ => Err(super::map_io_error(err)),
        };
    }
    if stx.stx_mask & libc::STATX_MNT_ID == 0 {
        return Ok(None);
    }
    Ok(Some(stx.stx_mnt_id))
}

/// Selects the mount entry that actually covers `canonical`: the
/// path's `st_dev` (major:minor) must match the entry, disambiguated
/// by `statx` mount id when available. Longest-prefix alone could
/// return a hidden deeper mount shadowed by an overmount (or miss
/// the covering mount entirely); the device/mount-id match cannot.
///
/// # Errors
///
/// If the post-canonicalization `stat`/`statx` metadata lookup
/// fails, the error is returned (`Ok(None)` only for a `NotFound`
/// race): an unverified longest-prefix guess could name the WRONG
/// mount, so it is never used as a fallback.
#[cfg(target_os = "linux")]
fn find_mount_for_path<'a>(
    entries: &'a [MountInfo],
    canonical: &Path,
) -> Result<Option<&'a MountInfo>, LinuxError> {
    use std::os::unix::fs::MetadataExt as _;

    let dev = match std::fs::metadata(canonical) {
        Ok(meta) => meta.dev(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(super::map_io_error(err)),
    };
    let major = libc::major(dev as libc::dev_t);
    let minor = libc::minor(dev as libc::dev_t);
    let mnt_id = match statx_mnt_id(canonical) {
        Ok(mnt_id) => mnt_id,
        Err(LinuxError::NotFound) => return Ok(None),
        Err(err) => return Err(err),
    };
    // Exact mount-id match first: `statx` reports the id of the
    // mount actually covering the path (the TOPMOST mount at that
    // point), which also disambiguates filesystems whose
    // mountinfo major:minor differs from `st_dev` (e.g. btrfs
    // subvolume binds).
    if let Some(mnt_id) = mnt_id {
        for entry in entries {
            if entry.mount_id == mnt_id && canonical.starts_with(Path::new(&entry.mount_point)) {
                return Ok(Some(entry));
            }
        }
        // `statx` yielded a valid mount id that is ABSENT from this
        // mountinfo snapshot: never fall back to device+path
        // matching, which could name a wrong hidden mount on the
        // same device. The caller retries the snapshot once, then
        // reports no mount (`Ok(None)`).
        return Ok(None);
    }
    let mut best: Option<&MountInfo> = None;
    let mut best_len = 0usize;
    for entry in entries {
        if entry.major != major || entry.minor != minor {
            continue;
        }
        if !canonical.starts_with(Path::new(&entry.mount_point)) {
            continue;
        }
        if best.is_none() || entry.mount_point.len() >= best_len {
            best = Some(entry);
            best_len = entry.mount_point.len();
        }
    }
    // A known device with no matching mountinfo entry means the
    // covering mount is not in the table; do NOT fall back to a
    // longest-prefix guess that could name a hidden mount.
    Ok(best)
}

/// Finds the active mount entry containing `path`.
///
/// # Errors
///
/// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets,
/// [`LinuxError::InvalidInput`] if `path` is empty, or [`LinuxError`] on
/// canonicalization or `/proc/self/mountinfo` failure.
pub fn find_mount(path: &Path) -> Result<Option<MountInfo>, LinuxError> {
    if path.as_os_str().is_empty() {
        return Err(LinuxError::InvalidInput("path must not be empty"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        if path.as_os_str().as_bytes().contains(&0) {
            return Err(LinuxError::InvalidInput("path must not contain NUL bytes"));
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
    }
    #[cfg(target_os = "linux")]
    {
        let canonical = std::fs::canonicalize(path).map_err(super::map_io_error)?;
        let entries = list()?;
        // Metadata errors propagate (never a prefix guess); a
        // `NotFound` race surfaces as `Ok(None)` from the helper.
        if let Some(found) = find_mount_for_path(&entries, &canonical)? {
            return Ok(Some(found.clone()));
        }
        // Retry the mountinfo snapshot ONCE (it may have raced a
        // mount/unmount), then report `Ok(None)` — never a
        // device+path fallback guess when `statx` gave a real id.
        let entries = list()?;
        Ok(find_mount_for_path(&entries, &canonical)?.cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_MOUNT_OPTIONS, MAX_OPTIONAL_FIELDS, parse_mountinfo};
    use crate::linux::LinuxError;

    #[test]
    fn space_spam_optional_fields_fail_fast_with_limit_exceeded() {
        // A line whose pre-dash section carries far more than
        // MAX_OPTIONAL_FIELDS single-space-separated tokens must be
        // rejected with LimitExceeded (streamed, never collected).
        let spam = "x ".repeat(MAX_OPTIONAL_FIELDS + 10);
        let line = format!("1 0 8:1 / /tmp rw {spam}- tmpfs src rw\n");
        let err = parse_mountinfo(&line).expect_err("space-spam optional fields must fail fast");
        assert!(
            matches!(err, LinuxError::LimitExceeded(_)),
            "expected LimitExceeded, got {err:?}"
        );
    }

    #[test]
    fn comma_spam_mount_options_fail_fast_with_limit_exceeded() {
        let opts = std::iter::repeat_n("o", MAX_MOUNT_OPTIONS + 10)
            .collect::<Vec<_>>()
            .join(",");
        let line = format!("1 0 8:1 / /tmp {opts} - tmpfs src rw\n");
        let err = parse_mountinfo(&line).expect_err("comma-spam mount options must fail fast");
        assert!(
            matches!(err, LinuxError::LimitExceeded(_)),
            "expected LimitExceeded, got {err:?}"
        );

        let line = format!("1 0 8:1 / /tmp rw - tmpfs src {opts}\n");
        let err = parse_mountinfo(&line).expect_err("comma-spam super options must fail fast");
        assert!(
            matches!(err, LinuxError::LimitExceeded(_)),
            "expected LimitExceeded, got {err:?}"
        );
    }

    #[test]
    fn well_formed_line_still_parses_with_optional_fields() {
        let entries =
            parse_mountinfo("36 35 98:0 / / rw,relatime shared:1 - xfs /dev/sda1 rw,inode64\n")
                .expect("well-formed mountinfo line must parse");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].optional_fields, vec!["shared:1"]);
        assert_eq!(entries[0].mount_options, vec!["rw", "relatime"]);
        assert_eq!(entries[0].super_options, vec!["rw", "inode64"]);
    }
}
