//! Shared async admission limit for NSS user/group lookups.
//!
//! Permits are acquired on the async task *before* `spawn_blocking`, then
//! moved into the blocking closure. Queued callers wait on Tokio and never
//! occupy a blocking-pool thread, and a cancelled async task cannot release
//! the permit while the lookup is still running.

use std::sync::{Arc, OnceLock};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const NSS_PERMITS: usize = 8;

/// Process-wide NSS lookup semaphore (8 in-flight blocking lookups).
pub(crate) fn nss_semaphore() -> &'static Arc<Semaphore> {
    static NSS_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
    NSS_SEMAPHORE.get_or_init(|| Arc::new(Semaphore::new(NSS_PERMITS)))
}

/// Acquires one NSS permit without occupying a blocking-pool thread.
///
/// Move the returned permit into the `spawn_blocking` closure so the slot
/// stays held until that lookup returns.
pub(crate) async fn acquire_nss_permit() -> Result<OwnedSemaphorePermit, &'static str> {
    Arc::clone(nss_semaphore())
        .acquire_owned()
        .await
        .map_err(|_| "NSS concurrency limiter closed")
}
