//! Current process state helpers backing `node:process`.
//!
//! All operations avoid `unsafe` code and handle non-UTF-8 environment variables
//! gracefully without panicking.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime};

use crate::error::{NodeCoreError, map_io_error};

static HRTIME_EPOCH: OnceLock<(Instant, SystemTime)> = OnceLock::new();

fn hrtime_epoch() -> (Instant, SystemTime) {
    *HRTIME_EPOCH.get_or_init(|| (Instant::now(), SystemTime::now()))
}

fn map_unix_error(context: &'static str, err: vaeljs_std::unix::UnixError) -> NodeCoreError {
    use vaeljs_std::unix::UnixError;
    match err {
        UnixError::UnsupportedPlatform => NodeCoreError::Unavailable {
            reason: "process identity query is not supported on this platform",
        },
        UnixError::InvalidInput(_) => NodeCoreError::InvalidInput {
            reason: "process identity query argument was rejected",
        },
        UnixError::NotFound => NodeCoreError::Unavailable {
            reason: "process identity query returned no result",
        },
        UnixError::PermissionDenied(source) => NodeCoreError::PermissionDenied { source },
        UnixError::LimitExceeded => NodeCoreError::Unavailable {
            reason: "process identity query exceeded safety limits",
        },
        UnixError::System(source) => NodeCoreError::Io { context, source },
        _ => NodeCoreError::Unavailable {
            reason: "process identity query failed",
        },
    }
}

/// Returns the current working directory of the process.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::cwd;
///
/// let dir = cwd().unwrap();
/// assert!(dir.is_absolute());
/// ```
pub fn cwd() -> Result<PathBuf, NodeCoreError> {
    std::env::current_dir().map_err(|err| map_io_error("get current working directory", err))
}

/// Changes the current working directory of the process.
///
/// Rejects empty paths and paths containing NUL bytes before delegating to
/// [`std::env::set_current_dir`].
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::{chdir, cwd};
///
/// let original = cwd().unwrap();
/// chdir(&original).unwrap();
/// assert_eq!(cwd().unwrap(), original);
/// ```
pub fn chdir(path: impl AsRef<Path>) -> Result<(), NodeCoreError> {
    let path = path.as_ref();
    let os = path.as_os_str();
    if os.is_empty() {
        return Err(NodeCoreError::InvalidPath {
            reason: "directory path must not be empty",
        });
    }
    if os.as_encoded_bytes().contains(&0) {
        return Err(NodeCoreError::InvalidPath {
            reason: "directory path must not contain a NUL byte",
        });
    }
    std::env::set_current_dir(path).map_err(|err| map_io_error("change working directory", err))
}

/// Returns a deterministic snapshot of UTF-8 environment `(key, value)` pairs.
///
/// Uses [`std::env::vars_os`] and skips entries whose key or value is not valid
/// UTF-8 rather than panicking. Empty keys, keys containing `=` or NUL (including
/// Windows drive pseudo-entries), and values containing NUL are skipped. Entries
/// are then sorted by key and value.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::env_entries;
///
/// let entries = env_entries();
/// assert!(entries.windows(2).all(|w| w[0].0 <= w[1].0));
/// ```
#[must_use]
pub fn env_entries() -> Vec<(String, String)> {
    normalize_env_entries(std::env::vars_os())
}

fn normalize_env_entries(
    iter: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = iter
        .into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, v)| {
            !k.is_empty() && !k.contains('=') && !k.contains('\0') && !v.contains('\0')
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    entries
}

/// Looks up a single environment variable by `key`.
///
/// Rejects empty keys and keys containing `=` or NUL bytes with
/// [`NodeCoreError::InvalidInput`]. Returns `Ok(None)` if unset, or
/// [`NodeCoreError::InvalidUtf8`] if the value is not valid UTF-8.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::env_get;
///
/// let missing = env_get("VAELJS_NODE_CORE_DEFINITELY_UNSET_VAR_12345").unwrap();
/// assert_eq!(missing, None);
/// ```
pub fn env_get(key: &str) -> Result<Option<String>, NodeCoreError> {
    if key.is_empty() {
        return Err(NodeCoreError::InvalidInput {
            reason: "environment variable key must not be empty",
        });
    }
    if key.contains('\0') || key.contains('=') {
        return Err(NodeCoreError::InvalidInput {
            reason: "environment variable key must not contain '=' or NUL",
        });
    }
    match std::env::var_os(key) {
        None => Ok(None),
        Some(val) => val
            .into_string()
            .map(Some)
            .map_err(|_| NodeCoreError::InvalidUtf8 {
                reason: "environment variable value is not valid UTF-8",
            }),
    }
}

/// Returns whether the host provides POSIX user and group identity queries.
///
/// This is `true` only on Unix targets where `getuid`/`geteuid`/`getgid`/
/// `getegid`/`getgroups` are actually available. It is `false` on Windows and
/// on `wasm32`, so callers can omit the corresponding `process` properties
/// instead of exposing functions that return `undefined`.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::identity_available;
///
/// #[cfg(unix)]
/// assert!(identity_available());
/// ```
#[must_use]
pub fn identity_available() -> bool {
    vaeljs_std::unix::user::is_available()
}

/// Returns the real user ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets (matching Node.js, where
/// `process.getuid` is unavailable on Windows).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::uid;
///
/// #[cfg(unix)]
/// assert!(uid().is_some());
/// ```
#[must_use]
pub fn uid() -> Option<u32> {
    vaeljs_std::unix::user::uid().ok()
}

/// Returns the effective user ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::euid;
///
/// #[cfg(unix)]
/// assert!(euid().is_some());
/// ```
#[must_use]
pub fn euid() -> Option<u32> {
    vaeljs_std::unix::user::euid().ok()
}

/// Returns the real group ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::gid;
///
/// #[cfg(unix)]
/// assert!(gid().is_some());
/// ```
#[must_use]
pub fn gid() -> Option<u32> {
    vaeljs_std::unix::user::gid().ok()
}

/// Returns the effective group ID of the current process on Unix.
///
/// Returns `None` on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::egid;
///
/// #[cfg(unix)]
/// assert!(egid().is_some());
/// ```
#[must_use]
pub fn egid() -> Option<u32> {
    vaeljs_std::unix::user::egid().ok()
}

/// Returns the supplementary group IDs of the current process on Unix,
/// including the effective group ID (matching Node.js `process.getgroups()`).
///
/// # Errors
///
/// Returns a [`NodeCoreError`] when the OS group query fails, or
/// [`NodeCoreError::Unavailable`] on non-Unix targets.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::{egid, groups};
///
/// #[cfg(unix)]
/// {
///     let groups = groups().unwrap();
///     let egid = egid().unwrap();
///     assert!(groups.contains(&egid));
/// }
/// ```
pub fn groups() -> Result<Vec<u32>, NodeCoreError> {
    let mut groups = vaeljs_std::unix::user::groups()
        .map_err(|err| map_unix_error("query supplementary groups", err))?;
    let egid = vaeljs_std::unix::user::egid()
        .map_err(|err| map_unix_error("query effective group ID", err))?;
    if !groups.contains(&egid) {
        groups.push(egid);
    }
    Ok(groups)
}

/// Returns the operating-system process identifier of the current process.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::pid;
///
/// assert!(pid() > 0);
/// ```
#[must_use]
pub fn pid() -> u32 {
    std::process::id()
}

/// Returns monotonic nanoseconds elapsed since an internal process epoch.
///
/// Backed by [`std::time::Instant`], suitable for high-resolution timing
/// (`process.hrtime.bigint()`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::process::hrtime_nanos;
///
/// let t1 = hrtime_nanos();
/// let t2 = hrtime_nanos();
/// assert!(t2 >= t1);
/// ```
#[must_use]
pub fn hrtime_nanos() -> u128 {
    let (epoch, _) = hrtime_epoch();
    epoch.elapsed().as_nanos()
}

/// Returns monotonic milliseconds elapsed since the process hrtime epoch.
///
/// This is the numeric counterpart of [`hrtime_nanos`] for hot timing paths
/// (`performance.now()`), avoiding a decimal-string round-trip per call.
/// Every runtime in the process (including worker threads) shares the same
/// epoch, so values are directly comparable across runtimes.
#[must_use]
pub fn hrtime_millis() -> f64 {
    hrtime_nanos() as f64 / 1_000_000.0
}

/// Returns the wall-clock time (milliseconds since the Unix epoch) at which
/// the process hrtime epoch was initialized.
///
/// All runtimes in the process observe the same value, which lets every
/// worker derive an identical `performance.timeOrigin`.
#[must_use]
pub fn hrtime_epoch_millis() -> f64 {
    let (_, wall) = hrtime_epoch();
    wall.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Returns the absolute pathname of the executable that started the current process,
/// matching Node.js `process.execPath`.
pub fn exec_path() -> Result<String, NodeCoreError> {
    let exe =
        std::env::current_exe().map_err(|err| map_io_error("get current executable path", err))?;
    exe.into_os_string()
        .into_string()
        .map_err(|_| NodeCoreError::InvalidUtf8 {
            reason: "current executable path is not valid UTF-8",
        })
}

/// Writes all `bytes` to standard output and flushes the stream, returning the
/// number of bytes written.
pub fn write_stdout(bytes: &[u8]) -> Result<usize, NodeCoreError> {
    let mut out = std::io::stdout().lock();
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map_err(|err| map_io_error("write to stdout", err))?;
    Ok(bytes.len())
}

/// Writes all `bytes` to standard error and flushes the stream, returning the
/// number of bytes written.
pub fn write_stderr(bytes: &[u8]) -> Result<usize, NodeCoreError> {
    let mut err_stream = std::io::stderr().lock();
    err_stream
        .write_all(bytes)
        .and_then(|()| err_stream.flush())
        .map_err(|err| map_io_error("write to stderr", err))?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn env_entries_filter_invalid_and_sort() {
        let input = [
            ("Z", "last"),
            ("=C:", "drive"),
            ("=D:", "drive"),
            ("", "empty"),
            ("A=B", "equals"),
            ("A\0B", "nul key"),
            ("BAD", "nul\0value"),
            ("A", "first"),
        ];
        let entries = normalize_env_entries(input.map(|(k, v)| (k.into(), v.into())));
        assert_eq!(
            entries,
            vec![("A".into(), "first".into()), ("Z".into(), "last".into())]
        );
    }

    #[test]
    fn env_get_validates_keys() {
        assert_eq!(
            env_get("").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            env_get("A=B").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
        assert_eq!(
            env_get("A\0B").unwrap_err().code(),
            NodeCoreErrorCode::InvalidInput
        );
    }

    #[test]
    fn chdir_validates_empty_and_nul() {
        assert_eq!(
            chdir("").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
        assert_eq!(
            chdir("bad\0dir").unwrap_err().code(),
            NodeCoreErrorCode::InvalidPath
        );
    }

    #[test]
    fn exec_path_and_stdio_writers_succeed() {
        let exe = exec_path().unwrap();
        assert!(!exe.is_empty());
        assert_eq!(write_stdout(b"").unwrap(), 0);
        assert_eq!(write_stderr(b"").unwrap(), 0);
    }
}
