//! Pure-Rust bounded `/proc/self/mountinfo` parser and mount point lookup
//! (`vael:linux/mounts`).

use std::path::Path;

use super::LinuxError;

/// Maximum `/proc/self/mountinfo` file size read (`8 MiB`).
pub const MAX_MOUNTINFO_BYTES: usize = 8 * 1024 * 1024;

/// Maximum mount entries parsed in a single query.
pub const MAX_MOUNT_ENTRIES: usize = 16_384;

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
        if entries.len() >= MAX_MOUNT_ENTRIES {
            return Err(LinuxError::LimitExceeded(
                "mountinfo entries exceeded limit",
            ));
        }

        // Kernel `show_mountinfo` separates fields with single spaces; do NOT
        // collapse empty tokens because `mount source` can be empty (`tmpfs  rw`).
        let tokens: Vec<&str> = trimmed.split(' ').collect();
        let dash_pos = tokens
            .iter()
            .position(|&t| t == "-")
            .ok_or(LinuxError::InvalidFormat(
                "mountinfo line missing '-' separator",
            ))?;
        if dash_pos < 6 || dash_pos + 3 >= tokens.len() {
            return Err(LinuxError::InvalidFormat(
                "mountinfo line has too few fields",
            ));
        }

        let mount_id = tokens[0]
            .parse::<u64>()
            .map_err(|_| LinuxError::InvalidFormat("invalid mount_id"))?;
        let parent_id = tokens[1]
            .parse::<u64>()
            .map_err(|_| LinuxError::InvalidFormat("invalid parent_id"))?;
        let (maj_str, min_str) = tokens[2]
            .split_once(':')
            .ok_or(LinuxError::InvalidFormat("invalid major:minor field"))?;
        let major = maj_str
            .parse::<u32>()
            .map_err(|_| LinuxError::InvalidFormat("invalid major device"))?;
        let minor = min_str
            .parse::<u32>()
            .map_err(|_| LinuxError::InvalidFormat("invalid minor device"))?;

        let root = unescape_mountinfo_field(tokens[3]);
        let mount_point = unescape_mountinfo_field(tokens[4]);
        if mount_point.is_empty() {
            return Err(LinuxError::InvalidFormat(
                "mountinfo line has empty mount_point",
            ));
        }
        let mount_options = tokens[5]
            .split(',')
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let optional_fields = tokens[6..dash_pos]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| (*s).to_owned())
            .collect();
        let fs_type = unescape_mountinfo_field(tokens[dash_pos + 1]);
        let source = unescape_mountinfo_field(tokens[dash_pos + 2]);
        let super_options = tokens[dash_pos + 3]
            .split(',')
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();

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
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
    }
    #[cfg(target_os = "linux")]
    {
        let canonical = std::fs::canonicalize(path).map_err(super::map_io_error)?;
        let entries = list()?;
        Ok(find_mount_in(&entries, &canonical).cloned())
    }
}
