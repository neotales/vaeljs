//! Shared VM bounds and deadline ownership rules.

use std::time::{Duration, Instant};

/// Reserved, engine-assigned script resource prefix; never an npm caller.
pub const ORIGIN_PREFIX: &str = "vael-vm:";
/// Maximum number of simultaneously retained realm allocations per
/// runtime. Realms are rooted for the runtime's lifetime (the host
/// sandbox object cannot be weakly tracked without a guest->host
/// ephemeron), so this is a bounded-lifetime cap rather than a
/// live-object cap; it was raised from 32 to 128 (NVM-07) so ordinary
/// `runInNewContext` loops and test runners are not starved, while
/// still bounding worst-case retained guest contexts.
pub const MAX_CONTEXTS: usize = 128;
/// Maximum UTF-8 bytes in code plus function parameter names.
pub const MAX_SCRIPT_BYTES: usize = 1_048_576;
/// Maximum UTF-8 bytes in each display metadata string.
pub const MAX_METADATA_BYTES: usize = 4096;
/// Maximum number of own sandbox keys at a synchronization boundary.
pub const MAX_SANDBOX_KEYS: usize = 4096;
/// Maximum number of function parameters or context extensions.
pub const MAX_PARAMETERS: usize = 256;
/// Maximum number of nested native VM calls.
pub const MAX_DEPTH: usize = 8;

/// Each executing call occupies one slot. An interrupt belongs to the first
/// deadline that fired, even if another deadline expires during unwinding.
#[derive(Default)]
pub struct Deadlines {
    frames: Vec<Option<Instant>>,
    expired: Option<usize>,
}

impl Deadlines {
    /// Push a frame; zero represents no explicit limit.
    pub fn push(&mut self, timeout_ms: u32) -> Option<usize> {
        let index = self.frames.len();
        if index == MAX_DEPTH {
            return None;
        }
        let deadline =
            (timeout_ms != 0).then(|| Instant::now() + Duration::from_millis(timeout_ms.into()));
        self.frames.push(deadline);
        Some(index)
    }

    /// Earliest absolute deadline, preferring the outer call on a tie.
    pub fn earliest(&self) -> Option<(Instant, usize)> {
        self.frames
            .iter()
            .enumerate()
            .filter_map(|(index, value)| value.map(|deadline| (deadline, index)))
            .min()
    }

    /// Mark the earliest deadline if it has elapsed; retain its ownership.
    pub fn interrupt(&mut self) -> bool {
        if self.expired.is_none()
            && let Some((deadline, index)) = self.earliest()
            && deadline <= Instant::now()
        {
            self.expired = Some(index);
        }
        self.expired.is_some()
    }

    /// Return the owner of an interruption, if any.
    pub fn expired(&self) -> Option<usize> {
        self.expired
    }

    /// Number of frames currently entered (including untimed frames).
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Leave the current frame; returns whether it owns the interruption.
    pub fn pop(&mut self, index: usize) -> bool {
        debug_assert_eq!(self.frames.len(), index + 1);
        self.frames.pop();
        if self.expired == Some(index) {
            self.expired = None;
            true
        } else {
            false
        }
    }
}
