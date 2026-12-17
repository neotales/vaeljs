//! POSIX process resource limit (`getrlimit` / `setrlimit`) inspection and
//! configuration (`vael:unix/rlimit`).

use super::UnixError;

/// POSIX resource limit categories supported across Linux, macOS, and FreeBSD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resource {
    /// Maximum number of open file descriptors (`RLIMIT_NOFILE`).
    NoFile,
    /// Maximum number of processes/threads for the real user ID (`RLIMIT_NPROC`).
    NProc,
    /// Maximum size of the process virtual address space in bytes (`RLIMIT_AS`).
    As,
    /// Maximum size of a core dump file in bytes (`RLIMIT_CORE`).
    Core,
    /// CPU time limit in seconds (`RLIMIT_CPU`).
    Cpu,
    /// Maximum size of files the process may create in bytes (`RLIMIT_FSIZE`).
    FSize,
    /// Maximum locked-in-memory address space in bytes (`RLIMIT_MEMLOCK`).
    MemLock,
    /// Maximum size of the process stack in bytes (`RLIMIT_STACK`).
    Stack,
}

impl Resource {
    /// Returns the canonical POSIX constant name (e.g. `"RLIMIT_NOFILE"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoFile => "RLIMIT_NOFILE",
            Self::NProc => "RLIMIT_NPROC",
            Self::As => "RLIMIT_AS",
            Self::Core => "RLIMIT_CORE",
            Self::Cpu => "RLIMIT_CPU",
            Self::FSize => "RLIMIT_FSIZE",
            Self::MemLock => "RLIMIT_MEMLOCK",
            Self::Stack => "RLIMIT_STACK",
        }
    }

    /// Parses a resource name such as `"nofile"` or `"RLIMIT_NOFILE"`
    /// (case-insensitive).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let upper = name.trim().to_ascii_uppercase();
        let normalized = upper.strip_prefix("RLIMIT_").unwrap_or(&upper);
        match normalized {
            "NOFILE" => Some(Self::NoFile),
            "NPROC" => Some(Self::NProc),
            "AS" | "VMEM" => Some(Self::As),
            "CORE" => Some(Self::Core),
            "CPU" => Some(Self::Cpu),
            "FSIZE" => Some(Self::FSize),
            "MEMLOCK" => Some(Self::MemLock),
            "STACK" => Some(Self::Stack),
            _ => None,
        }
    }
}

/// Largest finite `rlimit` that round-trips through a JavaScript safe integer.
pub const MAX_SAFE_RLIMIT: u64 = (1u64 << 53) - 1;

/// Soft and hard resource limits returned by [`get`] and applied by [`set`].
///
/// `None` represents `RLIM_INFINITY` (unlimited).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RLimit {
    /// Current soft limit (`None` = unlimited).
    pub soft: Option<u64>,
    /// Maximum hard limit (`None` = unlimited).
    pub hard: Option<u64>,
}

/// Returns `true` when POSIX `rlimit` primitives are available on this host.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(unix)
}

/// Queries the soft and hard limits for `resource` via `getrlimit(2)`.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets or
/// [`UnixError`] on OS failure.
pub fn get(resource: Resource) -> Result<RLimit, UnixError> {
    #[cfg(unix)]
    {
        let limit = unix_impl::get(resource)?;
        ensure_js_safe(limit)
    }
    #[cfg(not(unix))]
    {
        let _ = resource;
        Err(UnixError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
fn ensure_js_safe(limit: RLimit) -> Result<RLimit, UnixError> {
    for value in [limit.soft, limit.hard].into_iter().flatten() {
        if value > MAX_SAFE_RLIMIT {
            return Err(UnixError::LimitExceeded);
        }
    }
    Ok(limit)
}

/// Options for [`set_for_role`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RLimitSetOptions {
    /// Permit lowering the hard limit. Hard-limit decreases are irreversible
    /// for an unprivileged process.
    pub allow_destructive: bool,
}

/// Updates a resource limit for a trusted host role.
///
/// Workers are refused (`VAEL_UNIX_PERMISSION_DENIED`). Lowering the hard
/// limit requires [`RLimitSetOptions::allow_destructive`].
pub fn set_for_role(
    is_worker: bool,
    resource: Resource,
    soft: Option<u64>,
    hard: Option<u64>,
    options: RLimitSetOptions,
) -> Result<(), UnixError> {
    if is_worker {
        return Err(UnixError::PermissionDenied(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "workers cannot change process resource limits",
        )));
    }
    if !options.allow_destructive {
        #[cfg(unix)]
        {
            let current = unix_impl::get_raw(resource).map_err(|err| {
                UnixError::System(std::io::Error::other(format!(
                    "cannot read hard limit before set: {err}"
                )))
            })?;
            let lowers_hard = match hard {
                Some(new_h) => {
                    let Some(as_rlim) = libc::rlim_t::try_from(new_h).ok() else {
                        return Err(UnixError::InvalidInput(
                            "resource limit exceeds platform rlim_t range",
                        ));
                    };
                    as_rlim < current.rlim_max
                }
                None => false,
            };
            if lowers_hard {
                return Err(UnixError::InvalidInput(
                    "lowering a hard resource limit requires allowDestructive: true",
                ));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (resource, hard);
        }
    }
    set(resource, soft, hard)
}

/// Updates the soft and hard limits for `resource` via `setrlimit(2)`.
///
/// `None` encodes `RLIM_INFINITY`. Rejects `soft > hard` (including
/// `soft = None` with finite `hard`) before calling `setrlimit(2)`.
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] if `soft` exceeds `hard` or a value
/// exceeds platform `rlim_t` bounds, [`UnixError::UnsupportedPlatform`] on
/// non-Unix targets, or [`UnixError`] on OS failure (`EPERM` ->
/// `PermissionDenied`).
pub fn set(resource: Resource, soft: Option<u64>, hard: Option<u64>) -> Result<(), UnixError> {
    match (soft, hard) {
        (Some(s), Some(h)) if s > h => {
            return Err(UnixError::InvalidInput(
                "soft limit cannot exceed hard limit",
            ));
        }
        (None, Some(_)) => {
            return Err(UnixError::InvalidInput(
                "unlimited soft limit cannot exceed finite hard limit",
            ));
        }
        _ => {}
    }

    #[cfg(unix)]
    {
        unix_impl::set(resource, soft, hard)
    }
    #[cfg(not(unix))]
    {
        let _ = resource;
        Err(UnixError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix_impl {
    use std::io;
    use std::mem::MaybeUninit;

    use super::{RLimit, Resource};
    use crate::unix::{UnixError, map_io_error};

    #[allow(clippy::useless_conversion)]
    fn decode_rlim(val: libc::rlim_t) -> Result<Option<u64>, UnixError> {
        if val == libc::RLIM_INFINITY {
            return Ok(None);
        }
        u64::try_from(val)
            .map(Some)
            .map_err(|_| UnixError::InvalidInput("negative kernel rlimit value"))
    }

    #[allow(clippy::useless_conversion)]
    fn encode_rlim(val: Option<u64>) -> Result<libc::rlim_t, UnixError> {
        match val {
            None => Ok(libc::RLIM_INFINITY),
            Some(v) => {
                if let Ok(inf) = u64::try_from(libc::RLIM_INFINITY)
                    && v >= inf
                {
                    return Err(UnixError::InvalidInput(
                        "finite rlimit value must be less than RLIM_INFINITY",
                    ));
                }
                let raw = libc::rlim_t::try_from(v)
                    .map_err(|_| UnixError::InvalidInput("rlimit value exceeds platform rlim_t"))?;
                if raw == libc::RLIM_INFINITY {
                    return Err(UnixError::InvalidInput(
                        "finite rlimit value must be less than RLIM_INFINITY",
                    ));
                }
                Ok(raw)
            }
        }
    }

    pub(super) fn get_raw(resource: Resource) -> Result<libc::rlimit, UnixError> {
        let mut raw = MaybeUninit::<libc::rlimit>::uninit();
        let rc = unsafe {
            let res_id = match resource {
                Resource::NoFile => libc::RLIMIT_NOFILE,
                Resource::NProc => libc::RLIMIT_NPROC,
                Resource::As => libc::RLIMIT_AS,
                Resource::Core => libc::RLIMIT_CORE,
                Resource::Cpu => libc::RLIMIT_CPU,
                Resource::FSize => libc::RLIMIT_FSIZE,
                Resource::MemLock => libc::RLIMIT_MEMLOCK,
                Resource::Stack => libc::RLIMIT_STACK,
            };
            libc::getrlimit(res_id, raw.as_mut_ptr())
        };
        if rc != 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        Ok(unsafe { raw.assume_init() })
    }

    pub(super) fn get(resource: Resource) -> Result<RLimit, UnixError> {
        let mut raw = MaybeUninit::<libc::rlimit>::uninit();
        // SAFETY: `raw` is a valid writable `libc::rlimit`. Resource constants come
        // directly from `libc` so their integer type matches `getrlimit` on both
        // GNU (`__rlimit_resource_t`) and BSD/musl/macOS (`c_int`).
        let rc = unsafe {
            let res_id = match resource {
                Resource::NoFile => libc::RLIMIT_NOFILE,
                Resource::NProc => libc::RLIMIT_NPROC,
                Resource::As => libc::RLIMIT_AS,
                Resource::Core => libc::RLIMIT_CORE,
                Resource::Cpu => libc::RLIMIT_CPU,
                Resource::FSize => libc::RLIMIT_FSIZE,
                Resource::MemLock => libc::RLIMIT_MEMLOCK,
                Resource::Stack => libc::RLIMIT_STACK,
            };
            libc::getrlimit(res_id, raw.as_mut_ptr())
        };
        if rc != 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        // SAFETY: `getrlimit` succeeded and initialized `raw`.
        let rlim = unsafe { raw.assume_init() };
        Ok(RLimit {
            soft: decode_rlim(rlim.rlim_cur)?,
            hard: decode_rlim(rlim.rlim_max)?,
        })
    }

    pub(super) fn set(
        resource: Resource,
        soft: Option<u64>,
        hard: Option<u64>,
    ) -> Result<(), UnixError> {
        let rlim = libc::rlimit {
            rlim_cur: encode_rlim(soft)?,
            rlim_max: encode_rlim(hard)?,
        };
        // SAFETY: `rlim` is initialized and valid for the duration of `setrlimit`.
        let rc = unsafe {
            let res_id = match resource {
                Resource::NoFile => libc::RLIMIT_NOFILE,
                Resource::NProc => libc::RLIMIT_NPROC,
                Resource::As => libc::RLIMIT_AS,
                Resource::Core => libc::RLIMIT_CORE,
                Resource::Cpu => libc::RLIMIT_CPU,
                Resource::FSize => libc::RLIMIT_FSIZE,
                Resource::MemLock => libc::RLIMIT_MEMLOCK,
                Resource::Stack => libc::RLIMIT_STACK,
            };
            libc::setrlimit(res_id, &raw const rlim)
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(map_io_error(io::Error::last_os_error()))
        }
    }
}
