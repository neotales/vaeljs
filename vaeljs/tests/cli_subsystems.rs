//! Consolidated subsystem integration tests for the `vaeljs` (`vjs`) CLI crate.

use std::sync::{Mutex, MutexGuard};

/// Serializes crypto tests that mutate or observe process-global `test_support`
/// hooks (RNG failure flags, worker cancellation gates, and zeroization counters).
pub(crate) fn lock_crypto_test() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[path = "cli_subsystems/cron.rs"]
mod cron;
#[path = "cli_subsystems/crypto_hash_cancel.rs"]
mod crypto_hash_cancel;
#[path = "cli_subsystems/crypto_hash_worker.rs"]
mod crypto_hash_worker;
#[path = "cli_subsystems/crypto_password_cancel.rs"]
mod crypto_password_cancel;
#[path = "cli_subsystems/crypto_password_rng.rs"]
mod crypto_password_rng;
#[path = "cli_subsystems/crypto_password_worker.rs"]
mod crypto_password_worker;
#[path = "cli_subsystems/crypto_shamir_cancel.rs"]
mod crypto_shamir_cancel;
#[path = "cli_subsystems/crypto_shamir_rng.rs"]
mod crypto_shamir_rng;
#[path = "cli_subsystems/crypto_shamir_worker.rs"]
mod crypto_shamir_worker;
#[path = "cli_subsystems/crypto_shamir_zeroize.rs"]
mod crypto_shamir_zeroize;
#[cfg(feature = "vael-db")]
#[path = "cli_subsystems/db_migrate_cli.rs"]
mod db_migrate_cli;
#[cfg(feature = "vael-http")]
#[path = "cli_subsystems/http_timeouts.rs"]
mod http_timeouts;
#[path = "cli_subsystems/ssh_peer_close.rs"]
mod ssh_peer_close;
#[path = "cli_subsystems/uuid_cli.rs"]
mod uuid_cli;
#[path = "cli_subsystems/uuid_rng.rs"]
mod uuid_rng;
