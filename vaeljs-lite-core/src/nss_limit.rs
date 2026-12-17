//! Process-wide cap on concurrent Lite NSS lookups.
//!
//! Compiled whenever `vael-os` or `vael-unix` is enabled so user and unix
//! lookups share one 8-permit pool without pulling the rest of `platform_os`.

use std::sync::atomic::{AtomicUsize, Ordering};

static LITE_NSS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// Process-wide cap on concurrent Lite NSS lookups.
const LITE_NSS_LIMIT: usize = 8;

/// RAII permit for one NSS lookup. Drop releases the slot.
pub(crate) struct NssPermit;

impl Drop for NssPermit {
    fn drop(&mut self) {
        LITE_NSS_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Tries to reserve an NSS slot before a reactor job is submitted.
pub(crate) fn try_acquire_nss() -> bool {
    let mut current = LITE_NSS_IN_FLIGHT.load(Ordering::Acquire);
    loop {
        if current >= LITE_NSS_LIMIT {
            return false;
        }
        match LITE_NSS_IN_FLIGHT.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}
