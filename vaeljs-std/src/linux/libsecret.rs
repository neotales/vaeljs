//! freedesktop.org Secret Service (`libsecret-1.so.0`) via lazy runtime
//! `dlopen` (`vael:linux/libsecret`).
//!
//! Uses the `@neotales/linux-libsecret` `"org.freedesktop.Secret.Generic"`
//! schema with `"service"` and `"account"` string attributes, zero compile-time
//! `-lsecret-1` linkage, RAII cleanup guards, and [`zeroize::Zeroizing`] for
//! all secret buffers.

use zeroize::Zeroizing;

use super::LinuxError;

/// Canonical freedesktop.org generic secret schema name.
pub const GENERIC_SCHEMA_NAME: &str = "org.freedesktop.Secret.Generic";

/// libsecret default-collection alias (`SECRET_COLLECTION_DEFAULT`).
pub const SECRET_COLLECTION_DEFAULT: &str = "default";

/// libsecret session-collection alias (`SECRET_COLLECTION_SESSION`).
pub const SECRET_COLLECTION_SESSION: &str = "session";

/// D-Bus object-path prefix every explicit collection path must carry.
pub const SECRET_COLLECTION_PATH_PREFIX: &str = "/org/freedesktop/secrets/collection/";

/// Validates a Secret Service collection selector.
///
/// Accepted forms are exactly `"default"` ([`SECRET_COLLECTION_DEFAULT`]),
/// `"session"` ([`SECRET_COLLECTION_SESSION`]), or an explicit D-Bus
/// object path under [`SECRET_COLLECTION_PATH_PREFIX`] whose final
/// segment contains only `[A-Za-z0-9_]`. Anything else (bare aliases such
/// as `"login"`, `..`, extra slashes, whitespace, NUL, empty segment) is
/// rejected: collection paths are never fabricated from arbitrary names.
///
/// # Errors
///
/// Returns [`LinuxError::InvalidInput`] if validation fails.
pub fn validate_collection_selector(value: &str) -> Result<(), LinuxError> {
    if value == SECRET_COLLECTION_DEFAULT || value == SECRET_COLLECTION_SESSION {
        return Ok(());
    }
    if let Some(segment) = value.strip_prefix(SECRET_COLLECTION_PATH_PREFIX)
        && !segment.is_empty()
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Ok(());
    }
    Err(LinuxError::InvalidInput("invalid collection selector"))
}

/// Maximum accepted `service` or `account` identifier length in bytes.
pub const MAX_IDENTIFIER_BYTES: usize = 1024;

/// Maximum secret payload size in bytes (`1 MiB`).
pub const MAX_SECRET_BYTES: usize = 1024 * 1024;

/// Maximum entries returned by [`list_secrets`] or [`list_accounts`].
pub const MAX_LIST_ENTRIES: usize = 16_384;

/// Maximum items materialized by a single lookup/remove/list scan
/// across collections. Charged BEFORE each item pointer/string is
/// collected; exceeding it fails closed with
/// [`LinuxError::LimitExceeded`].
pub const MAX_SCAN_ITEMS: usize = 16_384;

/// Maximum cumulative label/attribute bytes copied by a single
/// lookup/remove/list scan. Each attribute/label byte length is
/// charged BEFORE its string is copied.
pub const MAX_SCAN_BYTES: usize = 8 * 1024 * 1024;

/// Default timeout applied to every synchronous Secret Service call
/// (5 seconds). Expiry cancels the underlying `GCancellable` and surfaces
/// as [`LinuxError::Timeout`].
pub const DEFAULT_TIMEOUT_MS: u64 = 5000;

/// Options controlling [`save_secret`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecretOptions {
    /// Human-readable label shown in keyring UIs (defaults to
    /// `"{service}:{account}"`). An empty string means "no label"; labels
    /// are display strings, not identifiers, so spaces are allowed.
    pub label: Option<String>,
    /// Target collection: `"default"`, `"session"`, or an explicit
    /// `/org/freedesktop/secrets/collection/<name>` D-Bus path (defaults
    /// to `"default"`). See [`validate_collection_selector`].
    pub collection: Option<String>,
    /// Per-call timeout in milliseconds driving `GCancellable`
    /// cancellation. `None` uses [`DEFAULT_TIMEOUT_MS`]; `Some(0)`
    /// disables the deadline (not recommended: the call may block
    /// indefinitely in libsecret).
    pub timeout_ms: Option<u64>,
}

/// Options controlling collection-scoped read/delete/list operations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookupOptions {
    /// Restrict the operation to a single collection: `"default"`,
    /// `"session"`, or an explicit
    /// `"/org/freedesktop/secrets/collection/<name>"` D-Bus path (see
    /// [`validate_collection_selector`]). `None` searches across all
    /// collections, matching the libsecret password APIs.
    pub collection: Option<String>,
    /// Per-call timeout in milliseconds; see [`SecretOptions::timeout_ms`].
    pub timeout_ms: Option<u64>,
}

impl LookupOptions {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn timeout_duration(&self) -> Option<std::time::Duration> {
        match self.timeout_ms {
            None => Some(std::time::Duration::from_millis(DEFAULT_TIMEOUT_MS)),
            Some(0) => None,
            Some(ms) => Some(std::time::Duration::from_millis(ms)),
        }
    }
}

impl SecretOptions {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn timeout_duration(&self) -> Option<std::time::Duration> {
        match self.timeout_ms {
            None => Some(std::time::Duration::from_millis(DEFAULT_TIMEOUT_MS)),
            Some(0) => None,
            Some(ms) => Some(std::time::Duration::from_millis(ms)),
        }
    }
}

/// Validates a human-readable secret `label`.
///
/// Unlike [`validate_identifier`], an empty label is allowed ("no label")
/// and spaces are permitted; only NUL/C0 controls (except tab) and
/// oversized values are rejected.
///
/// # Errors
///
/// Returns [`LinuxError::InvalidInput`] if validation fails.
pub fn validate_label(value: &str) -> Result<(), LinuxError> {
    if value.len() > MAX_IDENTIFIER_BYTES {
        return Err(LinuxError::InvalidInput("label exceeds max length"));
    }
    if value
        .bytes()
        .any(|b| b == 0 || (b < 0x20 && b != b'\t') || b == 0x7f)
    {
        return Err(LinuxError::InvalidInput(
            "label contains NUL or control characters",
        ));
    }
    Ok(())
}

/// Metadata entry returned by [`list_secrets`] (never contains secret bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretEntry {
    /// Service attribute value.
    pub service: String,
    /// Account attribute value.
    pub account: String,
    /// Optional human-readable label.
    pub label: Option<String>,
    /// Creation timestamp (Unix seconds) when reported by libsecret.
    pub created: Option<u64>,
    /// Last modification timestamp (Unix seconds) when reported by libsecret.
    pub modified: Option<u64>,
}

/// Validates a `service` or `account` identifier for Secret Service storage.
///
/// Rejects empty strings, interior NUL bytes, ASCII control characters, and
/// values exceeding [`MAX_IDENTIFIER_BYTES`].
///
/// # Errors
///
/// Returns [`LinuxError::InvalidInput`] if validation fails.
pub fn validate_identifier(value: &str) -> Result<(), LinuxError> {
    if value.is_empty() {
        return Err(LinuxError::InvalidInput("identifier must not be empty"));
    }
    if value.len() > MAX_IDENTIFIER_BYTES {
        return Err(LinuxError::InvalidInput("identifier exceeds max length"));
    }
    if value.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(LinuxError::InvalidInput(
            "identifier contains NUL or control characters",
        ));
    }
    Ok(())
}

/// Returns `true` when `libsecret-1.so.0`, `libglib-2.0.so.0`,
/// `libgio-2.0.so.0`, and a D-Bus session bus are present on this Linux host.
///
/// This is a cheap, non-blocking capability check: it verifies the
/// libraries load and a session-bus address/socket exists, but performs
/// **no** D-Bus round trip, so it cannot prove the Secret Service daemon
/// responds or that a writable collection exists. Use [`probe`] for a
/// live round-trip check.
///
/// Returns `false` cleanly on non-Linux hosts or headless containers without a
/// D-Bus session bus.
#[must_use]
pub fn is_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_impl::is_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Retrieves raw secret bytes for `(service, account)`, or `Ok(None)` if not
/// present.
///
/// # Errors
///
/// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets,
/// [`LinuxError::Unavailable`] if libsecret / D-Bus Secret Service is
/// unavailable, [`LinuxError::InvalidInput`] on invalid identifiers, or
/// [`LinuxError`] on Secret Service errors.
pub fn get_secret(service: &str, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
    get_secret_with_options(service, account, None)
}

/// Retrieves raw secret bytes for `(service, account)`, optionally scoped
/// to a collection and bounded by a timeout.
///
/// # Errors
///
/// Same as [`get_secret`], plus [`LinuxError::Timeout`] on deadline expiry.
pub fn get_secret_with_options(
    service: &str,
    account: &str,
    options: Option<&LookupOptions>,
) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    if let Some(opts) = options
        && let Some(ref coll) = opts.collection
    {
        validate_collection_selector(coll)?;
    }

    #[cfg(target_os = "linux")]
    {
        linux_impl::get_secret(service, account, options)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Performs a live Secret Service round trip (`secret_service_get_sync`
/// with a cancellable deadline) and returns `true` only when the daemon
/// responds. Prefer this over [`is_available`] when a hard availability
/// guarantee is required.
#[must_use]
pub fn probe() -> bool {
    probe_with_deadline(
        std::time::Instant::now() + std::time::Duration::from_millis(DEFAULT_TIMEOUT_MS),
    )
}

/// Like [`probe`], but bounded by the caller's absolute `deadline`
/// instant instead of a fresh default timeout: async callers that
/// already charged queueing time against an enqueue-time deadline
/// pass that same instant so admission waiting counts against the
/// same budget. An already-expired deadline returns `false`
/// immediately without touching the Secret Service, and the
/// remaining budget is recomputed AFTER the shared library load.
#[must_use]
pub fn probe_with_deadline(deadline: std::time::Instant) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_impl::probe_with_deadline(deadline)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = deadline;
        false
    }
}

/// Retrieves a UTF-8 secret string for `(service, account)`, or `Ok(None)` if
/// not present.
///
/// # Errors
///
/// Returns [`LinuxError::InvalidFormat`] if the stored secret is not valid
/// UTF-8 (scrubbing temporary buffers before returning), or any error from
/// [`get_secret`].
pub fn get_secret_string(
    service: &str,
    account: &str,
) -> Result<Option<Zeroizing<String>>, LinuxError> {
    get_secret_string_with_options(service, account, None)
}

/// Retrieves a UTF-8 secret string, optionally collection-scoped.
///
/// # Errors
///
/// Same as [`get_secret_string`], plus [`LinuxError::Timeout`] on expiry.
pub fn get_secret_string_with_options(
    service: &str,
    account: &str,
    options: Option<&LookupOptions>,
) -> Result<Option<Zeroizing<String>>, LinuxError> {
    let Some(bytes) = get_secret_with_options(service, account, options)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| LinuxError::InvalidFormat("secret payload is not valid UTF-8"))?;
    Ok(Some(Zeroizing::new(text.to_owned())))
}

/// Stores or replaces secret bytes for `(service, account)`.
///
/// # Errors
///
/// Returns [`LinuxError::UnsupportedPlatform`] on non-Linux targets,
/// [`LinuxError::Unavailable`] if libsecret / D-Bus Secret Service is
/// unavailable, [`LinuxError::InvalidInput`] on invalid identifiers/options or
/// oversized payload, or [`LinuxError`] on Secret Service failure.
pub fn save_secret(
    service: &str,
    account: &str,
    secret: &[u8],
    options: Option<&SecretOptions>,
) -> Result<(), LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    if secret.len() > MAX_SECRET_BYTES {
        return Err(LinuxError::LimitExceeded("secret payload exceeds 1 MiB"));
    }
    if let Some(opts) = options {
        if let Some(ref label) = opts.label {
            validate_label(label)?;
        }
        if let Some(ref coll) = opts.collection {
            validate_collection_selector(coll)?;
        }
    }

    #[cfg(target_os = "linux")]
    {
        linux_impl::save_secret(service, account, secret, options)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (secret, options);
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Deletes any stored secret for `(service, account)`.
///
/// Returns `Ok(true)` if an item was deleted or `Ok(false)` if none matched.
///
/// # Errors
///
/// Returns [`LinuxError`] on invalid input, missing Secret Service, or OS/D-Bus
/// failure.
pub fn remove_secret(service: &str, account: &str) -> Result<bool, LinuxError> {
    remove_secret_with_options(service, account, None)
}

/// Deletes any stored secret for `(service, account)`, optionally scoped
/// to a collection and bounded by a timeout.
///
/// # Errors
///
/// Same as [`remove_secret`], plus [`LinuxError::Timeout`] on expiry.
pub fn remove_secret_with_options(
    service: &str,
    account: &str,
    options: Option<&LookupOptions>,
) -> Result<bool, LinuxError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    if let Some(opts) = options
        && let Some(ref coll) = opts.collection
    {
        validate_collection_selector(coll)?;
    }

    #[cfg(target_os = "linux")]
    {
        linux_impl::remove_secret(service, account, options)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Lists stored secret metadata matching the generic schema, optionally
/// filtered to `service`.
///
/// # Errors
///
/// Returns [`LinuxError`] on invalid `service`, missing Secret Service, or
/// Secret Service failure.
pub fn list_secrets(service: Option<&str>) -> Result<Vec<SecretEntry>, LinuxError> {
    list_secrets_with_options(service, None)
}

/// Lists stored secret metadata, optionally scoped to a collection and
/// bounded by a timeout.
///
/// # Errors
///
/// Same as [`list_secrets`], plus [`LinuxError::Timeout`] on expiry.
pub fn list_secrets_with_options(
    service: Option<&str>,
    options: Option<&LookupOptions>,
) -> Result<Vec<SecretEntry>, LinuxError> {
    if let Some(svc) = service {
        validate_identifier(svc)?;
    }
    if let Some(opts) = options
        && let Some(ref coll) = opts.collection
    {
        validate_collection_selector(coll)?;
    }

    #[cfg(target_os = "linux")]
    {
        linux_impl::list_secrets(service, options)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
    }
}

/// Lists distinct account names stored under `service`.
///
/// # Errors
///
/// Returns [`LinuxError`] on invalid `service`, missing Secret Service, or
/// Secret Service failure.
pub fn list_accounts(service: &str) -> Result<Vec<String>, LinuxError> {
    list_accounts_with_options(service, None)
}

/// Lists distinct account names stored under `service`, optionally
/// scoped to a collection. De-duplication is O(n) via a hash set while
/// preserving first-seen order.
///
/// # Errors
///
/// Same as [`list_accounts`], plus [`LinuxError::Timeout`] on expiry.
pub fn list_accounts_with_options(
    service: &str,
    options: Option<&LookupOptions>,
) -> Result<Vec<String>, LinuxError> {
    validate_identifier(service)?;
    let entries = list_secrets_with_options(Some(service), options)?;
    let mut seen = std::collections::HashSet::new();
    let mut accounts = Vec::new();
    for entry in entries {
        if !entry.account.is_empty() && seen.insert(entry.account.clone()) {
            accounts.push(entry.account);
        }
    }
    Ok(accounts)
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
mod linux_impl {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::path::Path;
    use std::ptr;
    use std::sync::{Arc, Condvar, Mutex, OnceLock};

    use zeroize::Zeroizing;

    use super::{
        GENERIC_SCHEMA_NAME, LookupOptions, MAX_LIST_ENTRIES, MAX_SCAN_BYTES, MAX_SCAN_ITEMS,
        MAX_SECRET_BYTES, SecretEntry, SecretOptions,
    };
    use crate::linux::LinuxError;

    // Opaque GLib / libsecret C types.
    enum GHashTable {}
    enum SecretSchema {}
    enum SecretValue {}

    #[repr(C)]
    struct GError {
        domain: u32,
        code: c_int,
        message: *mut c_char,
    }

    #[repr(C)]
    struct GList {
        data: *mut c_void,
        next: *mut GList,
        prev: *mut GList,
    }

    const SECRET_SEARCH_ALL: c_int = 1 << 1;

    type HashFunc = unsafe extern "C" fn(*const c_void) -> u32;
    type EqualFunc = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;
    type DestroyNotify = unsafe extern "C" fn(*mut c_void);
    /// `GHFunc`: key/value/user-data callback for `g_hash_table_foreach`.
    type GHFunc = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);
    /// `g_dbus_connection_call_sync` signature (GIO): connection, bus
    /// name, object path, interface, method, parameters, reply type,
    /// flags, timeout (ms), cancellable, error -> reply `GVariant*`.
    type DBusConnectionCallSync = unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
        *const c_void,
        u32,
        c_int,
        *mut c_void,
        *mut *mut GError,
    ) -> *mut c_void;

    struct LibSecretApi {
        // GLib
        g_error_free: unsafe extern "C" fn(*mut GError),
        g_free: unsafe extern "C" fn(*mut c_void),
        g_object_unref: unsafe extern "C" fn(*mut c_void),
        g_list_free_full: unsafe extern "C" fn(*mut GList, Option<DestroyNotify>),
        g_hash_table_new_full: unsafe extern "C" fn(
            HashFunc,
            EqualFunc,
            Option<DestroyNotify>,
            Option<DestroyNotify>,
        ) -> *mut GHashTable,
        g_hash_table_insert:
            unsafe extern "C" fn(*mut GHashTable, *mut c_void, *mut c_void) -> c_int,
        g_hash_table_lookup: unsafe extern "C" fn(*mut GHashTable, *const c_void) -> *mut c_void,
        g_hash_table_unref: unsafe extern "C" fn(*mut GHashTable),
        /// Optional `g_hash_table_foreach` (GLib): used to charge EVERY
        /// inspected attribute key+value byte against `MAX_SCAN_BYTES`
        /// before any value is copied. `None` falls back to charging
        /// the known inspected keys individually.
        g_hash_table_foreach:
            Option<unsafe extern "C" fn(*mut GHashTable, Option<GHFunc>, *mut c_void)>,
        /// Optional `g_variant_unref` (GLib): releases the `GVariant`
        /// reply of the live D-Bus probe round-trip.
        g_variant_unref: Option<unsafe extern "C" fn(*mut c_void)>,
        g_str_hash: HashFunc,
        g_str_equal: EqualFunc,
        // `GCancellable` and `g_io_error_quark` live in GIO
        // (`libgio-2.0.so.0`), not GLib. The `dlopen` handle is kept
        // alive in this struct for the API's lifetime.
        #[allow(dead_code)] // keep-alive handle; never read directly
        gio_handle: *mut c_void,
        g_cancellable_new: unsafe extern "C" fn() -> *mut c_void,
        g_cancellable_cancel: unsafe extern "C" fn(*mut c_void),
        g_dbus_proxy_get_object_path: unsafe extern "C" fn(*mut c_void) -> *const c_char,
        /// Optional live-probe symbols (GIO): `g_bus_get_sync` +
        /// `g_dbus_connection_call_sync` force a real D-Bus round-trip
        /// (`org.freedesktop.DBus.Peer.Ping` on
        /// `org.freedesktop.secrets`) instead of trusting cached
        /// proxy properties.
        g_bus_get_sync:
            Option<unsafe extern "C" fn(c_int, *mut c_void, *mut *mut GError) -> *mut c_void>,
        g_dbus_connection_call_sync: Option<DBusConnectionCallSync>,
        gio_quark: u32,
        secret_quark: u32,
        // libsecret
        // Unscoped get/remove search ONCE via the password backend
        // (the SAME backend `save_secret`/`list_secrets` write and
        // read) and then read/delete the exact schema-verified items
        // from that search result — see `unscoped_find_verified`.
        secret_password_storev_sync: unsafe extern "C" fn(
            *const SecretSchema,
            *mut GHashTable,
            *const c_char,
            *const c_char,
            *const c_char,
            *mut c_void,
            *mut *mut GError,
        ) -> c_int,
        secret_password_searchv_sync: unsafe extern "C" fn(
            *const SecretSchema,
            *mut GHashTable,
            c_int,
            *mut c_void,
            *mut *mut GError,
        ) -> *mut GList,
        secret_retrievable_get_attributes: unsafe extern "C" fn(*mut c_void) -> *mut GHashTable,
        /// Optional `secret_retrievable_retrieve_secret_sync`: reads
        /// the secret from the EXACT `SecretRetrievable` item returned
        /// by `secret_password_searchv_sync` (no second password-API
        /// lookup that could return a different item).
        secret_retrievable_retrieve_secret_sync: Option<
            unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut GError) -> *mut SecretValue,
        >,
        secret_retrievable_get_label: unsafe extern "C" fn(*mut c_void) -> *mut c_char,
        secret_retrievable_get_created: unsafe extern "C" fn(*mut c_void) -> u64,
        secret_retrievable_get_modified: unsafe extern "C" fn(*mut c_void) -> u64,
        // Optional binary SecretValue symbols (libsecret >= 0.19)
        secret_password_storev_binary_sync: Option<
            unsafe extern "C" fn(
                *const SecretSchema,
                *mut GHashTable,
                *const c_char,
                *const c_char,
                *mut SecretValue,
                *mut c_void,
                *mut *mut GError,
            ) -> c_int,
        >,
        secret_value_new:
            Option<unsafe extern "C" fn(*const c_char, isize, *const c_char) -> *mut SecretValue>,
        secret_value_get:
            Option<unsafe extern "C" fn(*mut SecretValue, *mut usize) -> *const c_char>,
        secret_value_unref: Option<unsafe extern "C" fn(*mut c_void)>,
        // Real collection-scoped symbols (verified against upstream
        // libsecret headers and `nm -D libsecret-1.so.0`). All optional
        // so plain password-API operations still work on older builds;
        // collection-scoped operations require them.
        secret_service_get_type: Option<unsafe extern "C" fn() -> usize>,
        secret_service_open_sync: Option<
            unsafe extern "C" fn(
                usize,
                *const c_char,
                c_int,
                *mut c_void,
                *mut *mut GError,
            ) -> *mut c_void,
        >,
        secret_service_get_collections: Option<unsafe extern "C" fn(*mut c_void) -> *mut GList>,
        secret_collection_for_alias_sync: Option<
            unsafe extern "C" fn(
                *mut c_void,
                *const c_char,
                c_int,
                *mut c_void,
                *mut *mut GError,
            ) -> *mut c_void,
        >,
        secret_collection_load_items_sync:
            Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut GError) -> c_int>,
        secret_collection_get_items: Option<unsafe extern "C" fn(*mut c_void) -> *mut GList>,
        secret_item_get_attributes: Option<unsafe extern "C" fn(*mut c_void) -> *mut GHashTable>,
        secret_item_load_secret_sync:
            Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut GError) -> c_int>,
        // Per `secret-item.h`: `SecretValue *secret_item_get_secret(SecretItem *self)`
        // — exactly one argument; the secret must first be loaded with
        // `secret_item_load_secret_sync`.
        secret_item_get_secret: Option<unsafe extern "C" fn(*mut c_void) -> *mut SecretValue>,
        secret_item_delete_sync:
            Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut *mut GError) -> c_int>,
        /// `secret_item_get_type()` (libsecret): the `GType` of a
        /// real `SecretItem`. File-backend `SecretFileItem`s are
        /// `SecretRetrievable`s but NOT `SecretItem`s, so
        /// `secret_item_delete_sync` must never be called on them.
        secret_item_get_type: Option<unsafe extern "C" fn() -> usize>,
        /// `g_type_check_instance_is_a()` (libgobject): whether an
        /// instance is-a `SecretItem` (`SECRET_TYPE_ITEM`).
        g_type_check_instance_is_a: Option<unsafe extern "C" fn(*mut c_void, usize) -> c_int>,
        secret_item_get_schema_name: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_char>,
        // Singleton generic schema ("org.freedesktop.Secret.Generic")
        schema: *mut SecretSchema,
    }

    // SAFETY: GLib/libsecret functions invoked synchronously under valid D-Bus
    // connections are thread-safe to resolve once; schema is immutable after init.
    unsafe impl Send for LibSecretApi {}
    // SAFETY: See above.
    unsafe impl Sync for LibSecretApi {}

    static API: OnceLock<Option<LibSecretApi>> = OnceLock::new();

    /// ONE process-wide shared in-flight libsecret loader (R11-01):
    /// a single background thread resolves `load_api()` at most
    /// ONCE for the entire process lifetime and publishes the
    /// result here; every cold probe waits on this condvar bounded
    /// by its own deadline. Repeated timed-out probes therefore
    /// accumulate ZERO additional loader threads.
    /// Shared loader state: `Arc<(Mutex<Option<Result<&'static
    /// LibSecretApi, String>>>, Condvar)>`.
    type SharedLoader = Arc<(
        Mutex<Option<Result<&'static LibSecretApi, String>>>,
        Condvar,
    )>;

    /// One isolated shared-loader cell: the publication slot, the
    /// `started` claim, and (under test) the spawn counter and
    /// forced-failure switch all live together so each instance is
    /// fully independent. Production uses exactly one process-wide
    /// instance (`SHARED_LOADER` below, started at most once for the
    /// process lifetime); tests construct a fresh
    /// `SharedLoaderState::new()` each, so every test genuinely
    /// exercises cold startup (and concurrent contention) on its own
    /// cell with zero dependence on which sibling test ran first —
    /// no process-global test lock or delta counters needed.
    struct SharedLoaderState {
        loader: SharedLoader,
        /// Set when this cell's single loader thread spawn is
        /// claimed. Reset to `false` (under the loader mutex) ONLY
        /// when the spawn itself fails transiently, so the next cold
        /// probe retries spawning the shared loader instead of being
        /// poisoned by a permanent failure result.
        started: std::sync::atomic::AtomicBool,
        #[cfg(test)]
        spawns: std::sync::atomic::AtomicUsize,
        #[cfg(test)]
        force_spawn_failure: std::sync::atomic::AtomicBool,
    }

    impl SharedLoaderState {
        fn new() -> Self {
            Self {
                loader: Arc::new((Mutex::new(None), Condvar::new())),
                started: std::sync::atomic::AtomicBool::new(false),
                #[cfg(test)]
                spawns: std::sync::atomic::AtomicUsize::new(0),
                #[cfg(test)]
                force_spawn_failure: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn is_started(&self) -> bool {
            self.started.load(std::sync::atomic::Ordering::SeqCst)
        }

        #[cfg(test)]
        fn spawn_attempts(&self) -> usize {
            self.spawns.load(std::sync::atomic::Ordering::SeqCst)
        }

        #[cfg(test)]
        fn set_force_spawn_failure(&self) {
            self.force_spawn_failure
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// Claims and spawns this cell's ONE loader thread (at most
        /// one live loader per cell). See `ensure_shared_loader`.
        fn ensure_loader(&self) -> Result<(), LinuxError> {
            let shared = Arc::clone(&self.loader);
            if self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return Ok(());
            }
            #[cfg(test)]
            self.spawns
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            #[cfg(test)]
            let forced_failure = self
                .force_spawn_failure
                .swap(false, std::sync::atomic::Ordering::SeqCst);
            #[cfg(not(test))]
            let forced_failure = false;
            let spawned = if forced_failure {
                Err(std::io::Error::other(
                    "forced libsecret loader spawn failure",
                ))
            } else {
                let shared = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name("vaeljs-secret-loader".to_owned())
                    .spawn(move || {
                        let result = load_api()
                            .ok_or_else(|| "libsecret-1.so.0 is not available".to_owned());
                        let (lock, cv) = &*shared;
                        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        *slot = Some(result);
                        cv.notify_all();
                    })
            };
            if spawned.is_err() {
                let (lock, cv) = &*shared;
                let _slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                // Reset `started` under the loader mutex BEFORE any
                // waiter can observe an empty slot, and leave the
                // slot `None` (no permanent poisoned `Some(Err(..))`).
                self.started
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                cv.notify_all();
                return Err(LinuxError::Unavailable(
                    "failed to spawn libsecret loader thread",
                ));
            }
            Ok(())
        }
    }

    /// The ONE process-wide production loader cell.
    static SHARED_LOADER: OnceLock<SharedLoaderState> = OnceLock::new();

    unsafe fn sym<T>(handle: *mut c_void, name: &CStr) -> Option<T> {
        // SAFETY: `handle` is a valid `dlopen` handle and `name` is NUL-terminated.
        let ptr = unsafe { libc::dlsym(handle, name.as_ptr()) };
        if ptr.is_null() {
            None
        } else {
            // SAFETY: Caller specifies exact C symbol signature `T` matching `dlsym`.
            Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
        }
    }

    fn load_api() -> Option<&'static LibSecretApi> {
        API.get_or_init(|| unsafe {
            // Note: GLib/GObject types cannot be safely dlclosed once registered.
            let glib = libc::dlopen(
                c"libglib-2.0.so.0".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if glib.is_null() {
                return None;
            }
            let gobject = libc::dlopen(
                c"libgobject-2.0.so.0".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if gobject.is_null() {
                return None;
            }
            // GIO owns `GCancellable`, `g_io_error_quark`, and the
            // `GDBusProxy` accessors — these symbols do not exist in
            // `libglib-2.0.so.0`.
            let gio = libc::dlopen(
                c"libgio-2.0.so.0".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if gio.is_null() {
                return None;
            }
            let secret = libc::dlopen(
                c"libsecret-1.so.0".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if secret.is_null() {
                return None;
            }

            let g_error_free = sym(glib, c"g_error_free")?;
            let g_free = sym(glib, c"g_free")?;
            let g_object_unref = sym(gobject, c"g_object_unref")?;
            let g_list_free_full = sym(glib, c"g_list_free_full")?;
            let g_hash_table_new_full: unsafe extern "C" fn(
                HashFunc,
                EqualFunc,
                Option<DestroyNotify>,
                Option<DestroyNotify>,
            ) -> *mut GHashTable = sym(glib, c"g_hash_table_new_full")?;
            let g_hash_table_insert: unsafe extern "C" fn(
                *mut GHashTable,
                *mut c_void,
                *mut c_void,
            ) -> c_int = sym(glib, c"g_hash_table_insert")?;
            let g_hash_table_lookup = sym(glib, c"g_hash_table_lookup")?;
            let g_hash_table_unref: unsafe extern "C" fn(*mut GHashTable) =
                sym(glib, c"g_hash_table_unref")?;
            let g_hash_table_foreach: Option<
                unsafe extern "C" fn(*mut GHashTable, Option<GHFunc>, *mut c_void),
            > = sym(glib, c"g_hash_table_foreach");
            let g_variant_unref: Option<unsafe extern "C" fn(*mut c_void)> =
                sym(glib, c"g_variant_unref");
            let g_str_hash: HashFunc = sym(glib, c"g_str_hash")?;
            let g_str_equal: EqualFunc = sym(glib, c"g_str_equal")?;
            let g_cancellable_new: unsafe extern "C" fn() -> *mut c_void =
                sym(gio, c"g_cancellable_new")?;
            let g_cancellable_cancel: unsafe extern "C" fn(*mut c_void) =
                sym(gio, c"g_cancellable_cancel")?;
            let g_dbus_proxy_get_object_path: unsafe extern "C" fn(*mut c_void) -> *const c_char =
                sym(gio, c"g_dbus_proxy_get_object_path")?;
            let g_bus_get_sync: Option<
                unsafe extern "C" fn(c_int, *mut c_void, *mut *mut GError) -> *mut c_void,
            > = sym(gio, c"g_bus_get_sync");
            let g_dbus_connection_call_sync: Option<DBusConnectionCallSync> =
                sym(gio, c"g_dbus_connection_call_sync");
            let g_io_error_quark: unsafe extern "C" fn() -> u32 = sym(gio, c"g_io_error_quark")?;
            // SAFETY: `g_io_error_quark()` returns the stable GIO error domain.
            let gio_quark = g_io_error_quark();
            let secret_error_get_quark: Option<unsafe extern "C" fn() -> u32> =
                sym(secret, c"secret_error_get_quark");
            let secret_quark = secret_error_get_quark.map_or(0, |f| f());

            let secret_schema_newv: unsafe extern "C" fn(
                *const c_char,
                c_int,
                *mut GHashTable,
            ) -> *mut SecretSchema = sym(secret, c"secret_schema_newv")?;
            let secret_password_storev_sync = sym(secret, c"secret_password_storev_sync")?;
            let secret_password_searchv_sync = sym(secret, c"secret_password_searchv_sync")?;
            let secret_retrievable_get_attributes =
                sym(secret, c"secret_retrievable_get_attributes")?;
            let secret_retrievable_retrieve_secret_sync: Option<
                unsafe extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    *mut *mut GError,
                ) -> *mut SecretValue,
            > = sym(secret, c"secret_retrievable_retrieve_secret_sync");
            let secret_retrievable_get_label = sym(secret, c"secret_retrievable_get_label")?;
            let secret_retrievable_get_created = sym(secret, c"secret_retrievable_get_created")?;
            let secret_retrievable_get_modified = sym(secret, c"secret_retrievable_get_modified")?;

            let secret_password_storev_binary_sync =
                sym(secret, c"secret_password_storev_binary_sync");
            let secret_value_new = sym(secret, c"secret_value_new");
            let secret_value_get = sym(secret, c"secret_value_get");
            let secret_value_unref = sym(secret, c"secret_value_unref");
            let secret_service_get_type = sym(secret, c"secret_service_get_type");
            let secret_service_open_sync = sym(secret, c"secret_service_open_sync");
            let secret_service_get_collections = sym(secret, c"secret_service_get_collections");
            let secret_collection_for_alias_sync = sym(secret, c"secret_collection_for_alias_sync");
            let secret_collection_load_items_sync =
                sym(secret, c"secret_collection_load_items_sync");
            let secret_collection_get_items = sym(secret, c"secret_collection_get_items");
            let secret_item_get_attributes = sym(secret, c"secret_item_get_attributes");
            let secret_item_load_secret_sync = sym(secret, c"secret_item_load_secret_sync");
            let secret_item_get_secret = sym(secret, c"secret_item_get_secret");
            let secret_item_delete_sync = sym(secret, c"secret_item_delete_sync");
            let secret_item_get_type = sym(secret, c"secret_item_get_type");
            let g_type_check_instance_is_a = sym(gobject, c"g_type_check_instance_is_a");
            let secret_item_get_schema_name = sym(secret, c"secret_item_get_schema_name");

            // Build schema `"org.freedesktop.Secret.Generic"` with `"service"` and `"account"`.
            let attrs = g_hash_table_new_full(g_str_hash, g_str_equal, None, None);
            if attrs.is_null() {
                return None;
            }
            // SECRET_SCHEMA_ATTRIBUTE_STRING = 0 -> NULL pointer value.
            g_hash_table_insert(
                attrs,
                c"service".as_ptr().cast_mut().cast::<c_void>(),
                ptr::null_mut(),
            );
            g_hash_table_insert(
                attrs,
                c"account".as_ptr().cast_mut().cast::<c_void>(),
                ptr::null_mut(),
            );
            let schema_name = CString::new(GENERIC_SCHEMA_NAME).ok()?;
            // SECRET_SCHEMA_NONE = 0.
            let schema = secret_schema_newv(schema_name.as_ptr(), 0, attrs);
            g_hash_table_unref(attrs);
            if schema.is_null() {
                return None;
            }

            Some(LibSecretApi {
                g_error_free,
                g_free,
                g_object_unref,
                g_list_free_full,
                g_hash_table_new_full,
                g_hash_table_insert,
                g_hash_table_lookup,
                g_hash_table_unref,
                g_hash_table_foreach,
                g_variant_unref,
                g_str_hash,
                g_str_equal,
                gio_handle: gio,
                g_cancellable_new,
                g_cancellable_cancel,
                g_dbus_proxy_get_object_path,
                g_bus_get_sync,
                g_dbus_connection_call_sync,
                gio_quark,
                secret_quark,
                secret_password_storev_sync,
                secret_password_searchv_sync,
                secret_retrievable_get_attributes,
                secret_retrievable_retrieve_secret_sync,
                secret_retrievable_get_label,
                secret_retrievable_get_created,
                secret_retrievable_get_modified,
                secret_password_storev_binary_sync,
                secret_value_new,
                secret_value_get,
                secret_value_unref,
                secret_service_get_type,
                secret_service_open_sync,
                secret_service_get_collections,
                secret_collection_for_alias_sync,
                secret_collection_load_items_sync,
                secret_collection_get_items,
                secret_item_get_attributes,
                secret_item_load_secret_sync,
                secret_item_get_secret,
                secret_item_delete_sync,
                secret_item_get_type,
                g_type_check_instance_is_a,
                secret_item_get_schema_name,
                schema,
            })
        })
        .as_ref()
    }

    struct ErrorGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut GError,
    }

    impl Drop for ErrorGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` is an owned GLib `GError*`.
                unsafe { (self.api.g_error_free)(self.ptr) };
            }
        }
    }

    struct HashTableGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut GHashTable,
    }

    impl Drop for HashTableGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` is an owned `GHashTable*`.
                unsafe { (self.api.g_hash_table_unref)(self.ptr) };
            }
        }
    }

    struct SecretValueGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut SecretValue,
    }

    impl Drop for SecretValueGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null()
                && let Some(unref) = self.api.secret_value_unref
            {
                // SAFETY: `self.ptr` is an owned `SecretValue*`.
                unsafe { unref(self.ptr.cast::<c_void>()) };
            }
        }
    }

    struct GObjectGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut c_void,
    }

    impl Drop for GObjectGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` is an owned `GObject*`.
                unsafe { (self.api.g_object_unref)(self.ptr) };
            }
        }
    }

    /// How long a cancel timer waits: a relative duration, or until
    /// an absolute deadline (measured inside the timer thread).
    enum CancelWait {
        Duration(std::time::Duration),
        Deadline(std::time::Instant),
    }

    /// A `GCancellable` with a deadline timer thread.
    ///
    /// When `timeout` is `Some`, a timer thread waits on a condvar for the
    /// deadline and then calls `g_cancellable_cancel`. Dropping the guard
    /// signals the timer, joins it (promptly, via the condvar), and unrefs
    /// the cancellable, so the timer can never touch freed memory.
    struct CancellableGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut c_void,
        done: Option<std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
        timer: Option<std::thread::JoinHandle<()>>,
    }

    impl<'a> CancellableGuard<'a> {
        /// Creates a cancellable deadline guard.
        ///
        /// # Errors
        ///
        /// Returns [`LinuxError::System`] wrapping the OS error if the
        /// deadline timer thread cannot be spawned, or if
        /// `g_cancellable_new` returns null. Failing closed here means
        /// no Secret Service call ever runs without its deadline.
        fn new(
            api: &'a LibSecretApi,
            timeout: Option<std::time::Duration>,
        ) -> Result<Self, LinuxError> {
            let Some(duration) = timeout else {
                return Ok(Self {
                    api,
                    ptr: ptr::null_mut(),
                    done: None,
                    timer: None,
                });
            };
            Self::with_wait(api, CancelWait::Duration(duration))
        }

        /// Like [`Self::new`] with a relative duration, but bounded by
        /// an absolute `deadline`: the cancel timer computes its wait
        /// (`deadline.saturating_duration_since(Instant::now())`)
        /// INSIDE the timer thread, right before waiting — never from
        /// a relative duration computed before the thread spawned, so
        /// thread-start latency cannot push cancellation past the
        /// caller's absolute deadline.
        fn new_with_deadline(
            api: &'a LibSecretApi,
            deadline: std::time::Instant,
        ) -> Result<Self, LinuxError> {
            Self::with_wait(api, CancelWait::Deadline(deadline))
        }

        fn with_wait(api: &'a LibSecretApi, wait: CancelWait) -> Result<Self, LinuxError> {
            // SAFETY: `g_cancellable_new` returns a new `GCancellable*` (+1).
            let raw = unsafe { (api.g_cancellable_new)() };
            if raw.is_null() {
                return Err(LinuxError::System(std::io::Error::other(
                    "g_cancellable_new returned null",
                )));
            }
            let done =
                std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
            let timer = Self::spawn_cancel_timer(api.g_cancellable_cancel, raw, &done, wait);
            let timer = match timer {
                Ok(handle) => handle,
                Err(err) => {
                    // SAFETY: `raw` is the owned `GCancellable*` just created.
                    unsafe { (api.g_object_unref)(raw) };
                    return Err(LinuxError::System(err));
                }
            };
            Ok(Self {
                api,
                ptr: raw,
                done: Some(done),
                timer: Some(timer),
            })
        }

        fn spawn_cancel_timer(
            cancel: unsafe extern "C" fn(*mut c_void),
            raw: *mut c_void,
            done: &std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
            wait: CancelWait,
        ) -> std::io::Result<std::thread::JoinHandle<()>> {
            let ptr_usize = raw as usize;
            let timer_done = std::sync::Arc::clone(done);
            std::thread::Builder::new()
                .name("vaeljs-secret-cancel".to_owned())
                .spawn(move || {
                    // Absolute-deadline waits are measured HERE, inside
                    // the timer thread. Loop on the REMAINING time to
                    // the absolute deadline recomputed on every wakeup
                    // (`deadline.saturating_duration_since(now)`) until
                    // cancelled or the deadline passes, so spurious
                    // wakeups and thread-start skew can never stretch
                    // the deadline.
                    let target = match wait {
                        CancelWait::Duration(duration) => std::time::Instant::now() + duration,
                        CancelWait::Deadline(deadline) => deadline,
                    };
                    let (lock, cv) = &*timer_done;
                    let mut fired = lock.lock().unwrap_or_else(|p| p.into_inner());
                    loop {
                        if *fired {
                            return;
                        }
                        let remaining = target.saturating_duration_since(std::time::Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        let (guard, _) = cv
                            .wait_timeout(fired, remaining)
                            .unwrap_or_else(|p| p.into_inner());
                        fired = guard;
                    }
                    drop(fired);
                    // SAFETY: `ptr_usize` is the live `GCancellable*` owned by
                    // the guard; the guard stays alive until this thread is
                    // joined, and `g_cancellable_cancel` is thread-safe.
                    unsafe { cancel(ptr_usize as *mut c_void) };
                })
        }

        fn as_ptr(&self) -> *mut c_void {
            self.ptr
        }

        /// Signals the cancel timer and JOINS it (idempotent): after
        /// this returns the timer thread can never touch the
        /// cancellable again. `Drop` calls this too.
        fn signal_and_join(&mut self) {
            if let Some(done) = &self.done {
                let (lock, cv) = &**done;
                if let Ok(mut fired) = lock.lock() {
                    *fired = true;
                }
                cv.notify_all();
            }
            if let Some(timer) = self.timer.take() {
                let _ = timer.join();
            }
        }
    }

    impl Drop for CancellableGuard<'_> {
        fn drop(&mut self) {
            self.signal_and_join();
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` is an owned `GCancellable*`.
                unsafe { (self.api.g_object_unref)(self.ptr) };
            }
        }
    }

    struct GListGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut GList,
    }

    impl Drop for GListGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` is an owned `GList*` of `GObject*` items.
                unsafe { (self.api.g_list_free_full)(self.ptr, Some(self.api.g_object_unref)) };
            }
        }
    }

    struct GStrGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut c_char,
    }

    impl Drop for GStrGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was allocated by GLib and owned by caller.
                unsafe { (self.api.g_free)(self.ptr.cast::<c_void>()) };
            }
        }
    }

    fn has_dbus_session() -> bool {
        if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            && !addr.trim().is_empty()
        {
            return true;
        }
        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
            && !runtime_dir.trim().is_empty()
        {
            return Path::new(&runtime_dir).join("bus").exists();
        }
        false
    }

    /// In-memory-only session check for the deadline-bounded probe
    /// path: consults ONLY the environment, never the filesystem.
    /// A synchronous `stat` of `$XDG_RUNTIME_DIR/bus` on a stalled
    /// filesystem could block past the probe deadline before the
    /// `GCancellable` timer is even armed (R11-01); the guarded
    /// D-Bus round-trip itself decides reachability.
    fn has_dbus_session_env_only_from(dbus: Option<&str>, xdg_runtime_dir: Option<&str>) -> bool {
        dbus.is_some_and(|v| !v.trim().is_empty())
            || xdg_runtime_dir.is_some_and(|v| !v.trim().is_empty())
    }

    fn has_dbus_session_env_only() -> bool {
        has_dbus_session_env_only_from(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
            std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        )
    }

    fn shared_libsecret_loader() -> &'static SharedLoaderState {
        SHARED_LOADER.get_or_init(SharedLoaderState::new)
    }

    /// Claims and spawns the ONE shared loader thread (at most one
    /// live loader per process lifetime — R11-01). The thread
    /// resolves `load_api()` once and publishes the result on the
    /// shared condvar; later calls are no-ops while a loader is
    /// claimed or has published.
    ///
    /// A transient spawn failure (`EAGAIN`/`RLIMIT_NPROC`) does
    /// NOT poison cold probes: `started` is reset to `false`
    /// under the loader mutex, NO permanent `Some(Err(..))` is
    /// stored in the shared slot, and a transient error is
    /// returned for THIS probe only — the next cold probe
    /// retries spawning the single shared loader cleanly.
    fn ensure_shared_loader() -> Result<(), LinuxError> {
        shared_libsecret_loader().ensure_loader()
    }

    fn require_api() -> Result<&'static LibSecretApi, LinuxError> {
        if !has_dbus_session() {
            return Err(LinuxError::Unavailable(
                "D-Bus session bus is not available",
            ));
        }
        load_api().ok_or(LinuxError::Unavailable("libsecret-1.so.0 is not available"))
    }

    /// Deadline-bounded API acquisition for the probe path.
    ///
    /// * Warm path (`API` already initialized): ONLY the in-memory
    ///   environment check runs — NO synchronous filesystem `stat`
    ///   of `$XDG_RUNTIME_DIR/bus` (a stalled FS could block past
    ///   the deadline before cancellation is armed) and no loader
    ///   thread. The `GCancellable`-guarded D-Bus probe decides
    ///   reachability under the deadline timer.
    /// * Cold path: ONE process-wide shared loader thread (see
    ///   [`SHARED_LOADER`]) resolves the API at most once across
    ///   the whole process lifetime; every cold caller waits on
    ///   the shared condvar with
    ///   `deadline.saturating_duration_since(Instant::now())`
    ///   recomputed on each wakeup, returning `Timeout` at expiry.
    ///   Repeated timed-out probes spawn ZERO extra threads.
    fn require_api_with_deadline(
        deadline: std::time::Instant,
    ) -> Result<&'static LibSecretApi, LinuxError> {
        let expired = || LinuxError::Timeout("secret service probe deadline exceeded");
        if std::time::Instant::now() >= deadline {
            return Err(expired());
        }
        if let Some(cached) = API.get() {
            // Warm probe: env-only gate, never a filesystem stat.
            if !has_dbus_session_env_only() {
                return Err(LinuxError::Unavailable(
                    "D-Bus session bus is not available",
                ));
            }
            return cached
                .as_ref()
                .ok_or(LinuxError::Unavailable("libsecret-1.so.0 is not available"));
        }
        if !has_dbus_session_env_only() {
            return Err(LinuxError::Unavailable(
                "D-Bus session bus is not available",
            ));
        }
        // A transient loader-spawn failure surfaces ONLY to this
        // probe; the shared slot was left empty and `started`
        // reset, so the next cold probe retries cleanly.
        ensure_shared_loader()?;
        let shared = shared_libsecret_loader();
        let (lock, cv) = &*shared.loader;
        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if let Some(result) = slot.as_ref() {
                return match result {
                    Ok(api) => Ok(*api),
                    Err(_) => Err(LinuxError::Unavailable("libsecret-1.so.0 is not available")),
                };
            }
            if !shared.is_started() {
                // A concurrent claim's spawn failed transiently
                // (reset under this mutex + notified): fail this
                // probe transiently instead of waiting on an
                // empty slot until the deadline.
                return Err(LinuxError::Unavailable(
                    "failed to spawn libsecret loader thread",
                ));
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(expired());
            }
            let (guard, _) = cv
                .wait_timeout(slot, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slot = guard;
        }
    }

    pub(super) fn is_available() -> bool {
        // Cheap, non-blocking capability check: libraries load and a
        // session-bus address/socket exists. No D-Bus round trip, so this
        // never blocks on a hung Secret Service.
        has_dbus_session() && load_api().is_some()
    }

    /// Forces a LIVE D-Bus round-trip to the Secret Service:
    /// `org.freedesktop.DBus.Peer.Ping` on `org.freedesktop.secrets`
    /// over a freshly obtained session-bus connection. Unlike cached
    /// proxy properties (e.g. a flags-zero `secret_service_get_sync`
    /// proxy's collections list), success proves the daemon answered
    /// a synchronous method call just now.
    fn dbus_peer_ping(api: &LibSecretApi, cancellable_ptr: *mut c_void, timeout_ms: i32) -> bool {
        let (Some(get_bus), Some(call_sync)) =
            (api.g_bus_get_sync, api.g_dbus_connection_call_sync)
        else {
            return false;
        };
        // `G_BUS_TYPE_SESSION = 2` (`gio/gioenums.h`).
        let mut err_ptr: *mut GError = ptr::null_mut();
        // SAFETY: cancellable/error out-params valid across the call.
        let conn = unsafe { get_bus(2, cancellable_ptr, &raw mut err_ptr) };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let conn_guard = GObjectGuard { api, ptr: conn };
        if !err_guard.ptr.is_null() || conn_guard.ptr.is_null() {
            return false;
        }
        let mut err_ptr: *mut GError = ptr::null_mut();
        // SAFETY: all name strings are static NUL-terminated literals;
        // NULL parameters/reply-type accept any/no reply tuple.
        let reply = unsafe {
            call_sync(
                conn_guard.ptr,
                c"org.freedesktop.secrets".as_ptr(),
                c"/org/freedesktop/secrets".as_ptr(),
                c"org.freedesktop.DBus.Peer".as_ptr(),
                c"Ping".as_ptr(),
                ptr::null_mut(),
                ptr::null(),
                0,
                timeout_ms,
                cancellable_ptr,
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        if !err_guard.ptr.is_null() || reply.is_null() {
            return false;
        }
        if let Some(unref) = api.g_variant_unref {
            // SAFETY: `reply` is a transfer-full `GVariant*`.
            unsafe { unref(reply) };
        }
        true
    }

    pub(super) fn probe_with_deadline(deadline: std::time::Instant) -> bool {
        // The public probe API is boolean: a deadline expiry is
        // exactly `false` (never a late `true`).
        probe_with_deadline_inner(deadline).unwrap_or(false)
    }

    /// Deadline-checked probe core: the absolute `deadline` is
    /// checked BEFORE `require_api()`, AFTER it (cold `dlopen` of
    /// libsecret/glib/gobject/gio runs under a deadline-bounded
    /// loader waiter so it cannot silently overrun the budget —
    /// an overrun fails with `Timeout` here), before the D-Bus
    /// call, and AFTER the cancel timer thread is joined in both
    /// branches, so a late success is never reported as `Ok`.
    fn probe_with_deadline_inner(deadline: std::time::Instant) -> Result<bool, LinuxError> {
        let expired = || LinuxError::Timeout("secret service probe deadline exceeded");
        if std::time::Instant::now() >= deadline {
            return Err(expired());
        }
        // NOTE: no unguarded synchronous filesystem `stat` (e.g. of
        // `$XDG_RUNTIME_DIR/bus`) happens before cancellation is
        // armed here — `require_api_with_deadline` uses only the
        // in-memory environment on the warm path and the shared
        // loader condvar (deadline-bounded) on the cold path, so a
        // stalled filesystem can never bypass the deadline; the
        // GCancellable-guarded D-Bus call below runs directly
        // under the deadline timer.
        let api = require_api_with_deadline(deadline)?;
        if std::time::Instant::now() >= deadline {
            return Err(expired());
        }
        // The cancel timer derives its wait from the ABSOLUTE
        // deadline inside the timer thread (see
        // `CancellableGuard::new_with_deadline`).
        let mut cancellable = CancellableGuard::new_with_deadline(api, deadline)?;
        if std::time::Instant::now() >= deadline {
            return Err(expired());
        }
        // Real LIVE daemon round-trip: `secret_service_open_sync`
        // with `SECRET_SERVICE_LOAD_COLLECTIONS` connects to
        // `org.freedesktop.secrets` and loads its collections over
        // D-Bus — unlike a flags-zero `secret_service_get_sync`
        // proxy, which can succeed from cached proxy state while
        // the daemon is dead. Success means the daemon answered.
        let responded = if api.secret_service_get_type.is_some()
            && api.secret_service_open_sync.is_some()
        {
            open_service(api, cancellable.as_ptr()).is_ok()
        } else {
            // Older libsecret without the open symbols: force a live
            // D-Bus `Peer.Ping` round-trip instead of reading cached
            // proxy collections (NOT a cached-property read). The
            // D-Bus timeout is recomputed from the remaining budget
            // at call time.
            let timeout = deadline.saturating_duration_since(std::time::Instant::now());
            let timeout_ms = i32::try_from(timeout.as_millis().min(i64::from(i32::MAX) as u128))
                .unwrap_or(i32::MAX);
            dbus_peer_ping(api, cancellable.as_ptr(), timeout_ms)
        };
        // Join the cancel timer thread FIRST (after signaling
        // cancel), THEN the final deadline check: never return a
        // late success after the deadline has passed, and never
        // leave the timer running past this probe.
        cancellable.signal_and_join();
        if std::time::Instant::now() >= deadline {
            return Err(expired());
        }
        Ok(responded)
    }

    fn build_attrs<'a>(
        api: &'a LibSecretApi,
        service: Option<&CString>,
        account: Option<&CString>,
    ) -> Result<HashTableGuard<'a>, LinuxError> {
        // SAFETY: `g_str_hash` and `g_str_equal` match string keys owned on caller's stack.
        let ht =
            unsafe { (api.g_hash_table_new_full)(api.g_str_hash, api.g_str_equal, None, None) };
        if ht.is_null() {
            return Err(LinuxError::Unavailable(
                "failed to allocate GLib hash table",
            ));
        }
        let guard = HashTableGuard { api, ptr: ht };
        if let Some(svc) = service {
            // SAFETY: Static key `"service"` and stack-pinned `svc` outlive `guard`.
            unsafe {
                (api.g_hash_table_insert)(
                    guard.ptr,
                    c"service".as_ptr().cast_mut().cast::<c_void>(),
                    svc.as_ptr().cast_mut().cast::<c_void>(),
                );
            }
        }
        if let Some(acct) = account {
            // SAFETY: Static key `"account"` and stack-pinned `acct` outlive `guard`.
            unsafe {
                (api.g_hash_table_insert)(
                    guard.ptr,
                    c"account".as_ptr().cast_mut().cast::<c_void>(),
                    acct.as_ptr().cast_mut().cast::<c_void>(),
                );
            }
        }
        Ok(guard)
    }

    fn lookup_timeout(options: Option<&LookupOptions>) -> Option<std::time::Duration> {
        options.map_or_else(
            || Some(std::time::Duration::from_millis(super::DEFAULT_TIMEOUT_MS)),
            LookupOptions::timeout_duration,
        )
    }

    /// Validated collection selector for scoped operations.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum CollectionSelector {
        /// No collection option: unscoped password-API search across all
        /// collections.
        All,
        /// `"default"` (`SECRET_COLLECTION_DEFAULT`) or `"session"`
        /// (`SECRET_COLLECTION_SESSION`), resolved server-side via
        /// `secret_collection_for_alias_sync`.
        Alias(&'static str),
        /// Explicit validated `/org/freedesktop/secrets/collection/<segment>`
        /// D-Bus object path, matched against the service's loaded
        /// collections — never fabricated from a bare name.
        Path(String),
    }

    fn parse_collection_selector(
        collection: Option<&str>,
    ) -> Result<CollectionSelector, LinuxError> {
        let Some(name) = collection else {
            return Ok(CollectionSelector::All);
        };
        super::validate_collection_selector(name)?;
        match name {
            super::SECRET_COLLECTION_DEFAULT => {
                Ok(CollectionSelector::Alias(super::SECRET_COLLECTION_DEFAULT))
            }
            super::SECRET_COLLECTION_SESSION => {
                Ok(CollectionSelector::Alias(super::SECRET_COLLECTION_SESSION))
            }
            path => Ok(CollectionSelector::Path(path.to_owned())),
        }
    }

    /// Pure `GError` domain+code mapping. Numeric codes are interpreted
    /// *only* inside their owning domain:
    ///
    /// * GIO (`g_io_error_quark`): 14 = `G_IO_ERROR_PERMISSION_DENIED`,
    ///   19 = `G_IO_ERROR_CANCELLED`, 24 = `G_IO_ERROR_TIMED_OUT`,
    ///   1 = `G_IO_ERROR_NOT_FOUND`.
    /// * Secret (`secret_error_get_quark`): 2 = `IS_LOCKED`,
    ///   3 = `NO_SUCH_OBJECT`.
    ///
    /// Any other domain (including a zero/unloaded quark) collapses to
    /// `Unavailable` — numeric fallbacks are never applied cross-domain.
    fn map_gerror_codes(
        domain: u32,
        code: c_int,
        gio_quark: u32,
        secret_quark: u32,
        context: &'static str,
    ) -> LinuxError {
        if gio_quark != 0 && domain == gio_quark {
            return match code {
                14 => LinuxError::PermissionDenied(context),
                19 | 24 => LinuxError::Timeout(context),
                1 => LinuxError::NotFound,
                _ => LinuxError::Unavailable(context),
            };
        }
        if secret_quark != 0 && domain == secret_quark {
            return match code {
                2 => LinuxError::PermissionDenied("secret collection is locked"),
                3 => LinuxError::NotFound,
                _ => LinuxError::Unavailable(context),
            };
        }
        LinuxError::Unavailable(context)
    }

    /// Maps a `GError` by domain first, then code. Never echoes
    /// `(*err).message`, which may embed caller input.
    fn map_gerror(api: &LibSecretApi, context: &'static str, err: *mut GError) -> LinuxError {
        if err.is_null() {
            return LinuxError::Unavailable(context);
        }
        // SAFETY: `err` is non-null `GError*`.
        let (domain, code) = unsafe { ((*err).domain, (*err).code) };
        map_gerror_codes(domain, code, api.gio_quark, api.secret_quark, context)
    }

    /// Maps a failed store/clear result. A false return with a null
    /// `GError` means libsecret hit a `G_CRITICAL` assertion (typically
    /// "no writable default collection"), which deserves its own message.
    fn map_store_error(
        api: &LibSecretApi,
        context: &'static str,
        ok: c_int,
        err: *mut GError,
    ) -> Result<(), LinuxError> {
        if ok != 0 && err.is_null() {
            return Ok(());
        }
        if err.is_null() {
            return Err(LinuxError::Unavailable(
                "secret service has no writable collection",
            ));
        }
        Err(map_gerror(api, context, err))
    }

    /// `SECRET_SERVICE_LOAD_COLLECTIONS` (`secret-service.h`).
    const SECRET_SERVICE_LOAD_COLLECTIONS: c_int = 1 << 2;
    /// `SECRET_COLLECTION_LOAD_ITEMS` (`secret-collection.h`).
    const SECRET_COLLECTION_LOAD_ITEMS: c_int = 1 << 1;

    /// Owned service/collection/item-list context for scoped operations.
    /// Guards are kept alive for as long as item pointers are used;
    /// `secret_collection_get_items` and `secret_service_get_collections`
    /// lists are transfer-full (each element is ref'd), matching
    /// [`GListGuard`]'s free-with-`g_object_unref` behaviour.
    struct CollectionItems<'a> {
        _service: GObjectGuard<'a>,
        _collections: Option<GListGuard<'a>>,
        _collection: Option<GObjectGuard<'a>>,
        items: GListGuard<'a>,
    }

    fn open_service<'a>(
        api: &'a LibSecretApi,
        cancellable: *mut c_void,
    ) -> Result<GObjectGuard<'a>, LinuxError> {
        let get_type = api.secret_service_get_type.ok_or(LinuxError::Unavailable(
            "collection-scoped operations require secret_service_open_sync",
        ))?;
        let open_sync = api.secret_service_open_sync.ok_or(LinuxError::Unavailable(
            "collection-scoped operations require secret_service_open_sync",
        ))?;
        let mut err_ptr: *mut GError = ptr::null_mut();
        // SAFETY: `SECRET_TYPE_SERVICE` from `secret_service_get_type()`;
        // NULL bus name selects the default `org.freedesktop.secrets`.
        let svc = unsafe {
            open_sync(
                get_type(),
                ptr::null(),
                SECRET_SERVICE_LOAD_COLLECTIONS,
                cancellable,
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let svc_guard = GObjectGuard { api, ptr: svc };
        if svc_guard.ptr.is_null() {
            return Err(map_gerror(api, "secret service unavailable", err_guard.ptr));
        }
        Ok(svc_guard)
    }

    fn load_collection_items(
        api: &LibSecretApi,
        collection: *mut c_void,
        cancellable: *mut c_void,
    ) -> Result<(), LinuxError> {
        if let Some(load_items) = api.secret_collection_load_items_sync {
            let mut err_ptr: *mut GError = ptr::null_mut();
            // SAFETY: `collection` is a valid `SecretCollection*`.
            let ok = unsafe { load_items(collection, cancellable, &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            if !err_guard.ptr.is_null() {
                return Err(map_gerror(
                    api,
                    "secret collection load failed",
                    err_guard.ptr,
                ));
            }
            let _ = ok;
        }
        Ok(())
    }

    fn collection_items<'a>(
        api: &'a LibSecretApi,
        selector: &CollectionSelector,
        cancellable: *mut c_void,
    ) -> Result<CollectionItems<'a>, LinuxError> {
        let get_items_fn = api
            .secret_collection_get_items
            .ok_or(LinuxError::Unavailable(
                "collection-scoped operations require secret_collection_get_items",
            ))?;
        let service = open_service(api, cancellable)?;
        let (collections, collection_guard, collection_ptr) = match selector {
            CollectionSelector::Alias(alias) => {
                let for_alias =
                    api.secret_collection_for_alias_sync
                        .ok_or(LinuxError::Unavailable(
                            "collection alias lookup requires secret_collection_for_alias_sync",
                        ))?;
                let c_alias =
                    CString::new(*alias).map_err(|_| LinuxError::InvalidInput("NUL in alias"))?;
                let mut err_ptr: *mut GError = ptr::null_mut();
                // SAFETY: service and alias are valid for the call.
                let coll = unsafe {
                    for_alias(
                        service.ptr,
                        c_alias.as_ptr(),
                        SECRET_COLLECTION_LOAD_ITEMS,
                        cancellable,
                        &raw mut err_ptr,
                    )
                };
                let err_guard = ErrorGuard { api, ptr: err_ptr };
                let coll_guard = GObjectGuard { api, ptr: coll };
                if coll_guard.ptr.is_null() {
                    // `secret_collection_for_alias_sync` returns NULL with
                    // no error state when the alias does not resolve.
                    if err_guard.ptr.is_null() {
                        return Err(LinuxError::NotFound);
                    }
                    return Err(map_gerror(
                        api,
                        "secret collection unavailable",
                        err_guard.ptr,
                    ));
                }
                let ptr = coll_guard.ptr;
                (None, Some(coll_guard), ptr)
            }
            CollectionSelector::Path(path) => {
                let get_collections =
                    api.secret_service_get_collections
                        .ok_or(LinuxError::Unavailable(
                            "collection path lookup requires secret_service_get_collections",
                        ))?;
                // SAFETY: `service.ptr` is a valid `SecretService*`.
                let list = unsafe { get_collections(service.ptr) };
                let list_guard = GListGuard { api, ptr: list };
                let mut found: *mut c_void = ptr::null_mut();
                let mut cur = list_guard.ptr;
                let mut scanned_collections: usize = 0;
                while !cur.is_null() {
                    scanned_collections += 1;
                    if scanned_collections > MAX_SCAN_ITEMS {
                        return Err(LinuxError::LimitExceeded(
                            "secret scan item budget exceeded",
                        ));
                    }
                    // SAFETY: `cur` is a valid `GList` node.
                    let coll = unsafe { (*cur).data };
                    cur = unsafe { (*cur).next };
                    if coll.is_null() {
                        continue;
                    }
                    // SAFETY: collections are `GDBusProxy` objects;
                    // the returned path is borrowed.
                    let obj_path = unsafe { (api.g_dbus_proxy_get_object_path)(coll) };
                    if obj_path.is_null() {
                        continue;
                    }
                    let text = unsafe { CStr::from_ptr(obj_path) }.to_string_lossy();
                    if text == path.as_str() {
                        found = coll;
                        break;
                    }
                }
                if found.is_null() {
                    return Err(LinuxError::NotFound);
                }
                (Some(list_guard), None, found)
            }
            CollectionSelector::All => {
                return Err(LinuxError::Unavailable(
                    "unscoped operation does not resolve a collection",
                ));
            }
        };
        load_collection_items(api, collection_ptr, cancellable)?;
        // SAFETY: `collection_ptr` names a live collection owned by the
        // alias guard or the collections list above.
        let items_ptr = unsafe { get_items_fn(collection_ptr) };
        // Wrap the transfer-full `GList` in its guard IMMEDIATELY —
        // before the item-limit check below — so an over-budget
        // rejection (or any early return) frees the list nodes AND
        // unrefs every item instead of leaking them.
        let items_guard = GListGuard {
            api,
            ptr: items_ptr,
        };
        // Bound the materialized item list INCREMENTALLY, as each
        // node is inspected, before any caller walks it again or
        // pulls attributes: more than `MAX_SCAN_ITEMS` items in one
        // collection fails closed instead of materializing an
        // unbounded scan.
        {
            let mut scanned: usize = 0;
            let mut cur = items_guard.ptr;
            while !cur.is_null() {
                scanned += 1;
                if scanned > MAX_SCAN_ITEMS {
                    return Err(LinuxError::LimitExceeded(
                        "secret scan item budget exceeded",
                    ));
                }
                // SAFETY: `cur` is a valid `GList` node.
                cur = unsafe { (*cur).next };
            }
        }
        Ok(CollectionItems {
            _service: service,
            _collections: collections,
            _collection: collection_guard,
            items: items_guard,
        })
    }

    /// Copies the `service`/`account` attributes of `item` (if the
    /// `secret_item_get_attributes` accessor is available), charging
    /// each value's byte length against `scan_bytes` BEFORE copying.
    fn item_service_account(
        api: &LibSecretApi,
        item: *mut c_void,
        scan_bytes: &mut usize,
    ) -> Result<(Option<String>, Option<String>), LinuxError> {
        let Some(get_attrs) = api.secret_item_get_attributes else {
            return Ok((None, None));
        };
        // SAFETY: `item` is a valid `SecretItem*`; the returned table is
        // transfer-full and released by the guard after copying.
        let table_ptr = unsafe { get_attrs(item) };
        let table = HashTableGuard {
            api,
            ptr: table_ptr,
        };
        if table.ptr.is_null() {
            return Ok((None, None));
        }
        let mut lookup = |key: &CStr| -> Result<Option<String>, LinuxError> {
            // SAFETY: static key; values are borrowed NUL-terminated
            // strings owned by the table.
            let value_ptr =
                unsafe { (api.g_hash_table_lookup)(table.ptr, key.as_ptr().cast::<c_void>()) }
                    .cast::<c_char>();
            if value_ptr.is_null() {
                charge_scan_bytes(scan_bytes, cstr_len(key.as_ptr()))?;
                Ok(None)
            } else {
                // Charge the inspected key AND value bytes before copying.
                charge_scan_bytes(
                    scan_bytes,
                    cstr_len(key.as_ptr()).saturating_add(cstr_len(value_ptr)),
                )?;
                Ok(Some(
                    unsafe { CStr::from_ptr(value_ptr) }
                        .to_string_lossy()
                        .into_owned(),
                ))
            }
        };
        Ok((lookup(c"service")?, lookup(c"account")?))
    }

    /// Byte-exact attribute comparison WITHOUT copying the value.
    /// The borrowed value's length is still charged against
    /// `scan_bytes` (before the comparison) so scanning many items
    /// cannot consume unbounded attribute bytes across the scan.
    fn item_attr_equals(
        api: &LibSecretApi,
        item: *mut c_void,
        key: &CStr,
        want: &[u8],
        scan_bytes: &mut usize,
    ) -> Result<bool, LinuxError> {
        let Some(get_attrs) = api.secret_item_get_attributes else {
            return Ok(false);
        };
        // SAFETY: `item` is a valid `SecretItem*`; table is transfer-full.
        let table_ptr = unsafe { get_attrs(item) };
        let table = HashTableGuard {
            api,
            ptr: table_ptr,
        };
        if table.ptr.is_null() {
            return Ok(false);
        }
        // SAFETY: static key; value is a borrowed NUL-terminated string.
        let value_ptr =
            unsafe { (api.g_hash_table_lookup)(table.ptr, key.as_ptr().cast::<c_void>()) }
                .cast::<c_char>();
        if value_ptr.is_null() {
            charge_scan_bytes(scan_bytes, cstr_len(key.as_ptr()))?;
            return Ok(false);
        }
        // Charge the inspected key AND value bytes before comparing.
        charge_scan_bytes(
            scan_bytes,
            cstr_len(key.as_ptr()).saturating_add(cstr_len(value_ptr)),
        )?;
        // SAFETY: `value_ptr` is a valid NUL-terminated string.
        Ok(unsafe { CStr::from_ptr(value_ptr) }.to_bytes() == want)
    }

    /// Fail-closed schema check for collection-scoped operations:
    /// only items whose `xdg:schema` matches the schema
    /// `save_secret` writes ([`GENERIC_SCHEMA_NAME`]) are read,
    /// listed, or deleted, so another application's item that merely
    /// shares `service`/`account` attributes in the same collection
    /// is never touched. The schema-name accessor is the fallback
    /// when the attribute table is unavailable. Comparison is
    /// byte-exact with no string copy.
    fn item_schema_matches(
        api: &LibSecretApi,
        item: *mut c_void,
        scan_bytes: &mut usize,
    ) -> Result<bool, LinuxError> {
        if item_attr_equals(
            api,
            item,
            c"xdg:schema",
            GENERIC_SCHEMA_NAME.as_bytes(),
            scan_bytes,
        )? {
            return Ok(true);
        }
        let Some(get_name) = api.secret_item_get_schema_name else {
            return Ok(false);
        };
        // SAFETY: `item` is a valid `SecretItem*`; returned string is
        // transfer-full (`gchar*`, freed with `g_free` by the guard).
        let ptr = unsafe { get_name(item) };
        let guard = GStrGuard { api, ptr };
        if guard.ptr.is_null() {
            return Ok(false);
        }
        charge_scan_bytes(scan_bytes, cstr_len(guard.ptr))?;
        // SAFETY: `guard.ptr` is a valid NUL-terminated string.
        Ok(unsafe { CStr::from_ptr(guard.ptr) }.to_bytes() == GENERIC_SCHEMA_NAME.as_bytes())
    }

    fn item_matches(
        api: &LibSecretApi,
        item: *mut c_void,
        service: &str,
        account: &str,
        scan_bytes: &mut usize,
    ) -> Result<bool, LinuxError> {
        if !item_schema_matches(api, item, scan_bytes)? {
            return Ok(false);
        }
        Ok(
            item_attr_equals(api, item, c"service", service.as_bytes(), scan_bytes)?
                && item_attr_equals(api, item, c"account", account.as_bytes(), scan_bytes)?,
        )
    }

    /// Charges `n` copied label/attribute bytes against the scan
    /// budget BEFORE the bytes are copied; exceeding
    /// [`MAX_SCAN_BYTES`] fails closed with `LimitExceeded`.
    fn charge_scan_bytes(total: &mut usize, n: usize) -> Result<(), LinuxError> {
        *total = total.checked_add(n).ok_or(LinuxError::LimitExceeded(
            "secret scan byte budget exceeded",
        ))?;
        if *total > MAX_SCAN_BYTES {
            return Err(LinuxError::LimitExceeded(
                "secret scan byte budget exceeded",
            ));
        }
        Ok(())
    }

    /// Byte length of a borrowed C string (0 for NULL) without
    /// copying it — used to charge the scan budget before copying.
    fn cstr_len(ptr: *const c_char) -> usize {
        if ptr.is_null() {
            0
        } else {
            // SAFETY: `ptr` is a valid NUL-terminated string.
            unsafe { CStr::from_ptr(ptr) }.to_bytes().len()
        }
    }

    /// Charges EVERY attribute key+value byte of an inspected item's
    /// attribute table against `scan_bytes` BEFORE any value is
    /// copied or compared. Uses `g_hash_table_foreach` when available
    /// (summing all key/value lengths in C without copying); the
    /// fallback charges the known inspected keys (`service`,
    /// `account`, `xdg:schema`) individually. Exceeding
    /// [`MAX_SCAN_BYTES`] fails closed with `LimitExceeded`.
    fn charge_all_table_attrs(
        api: &LibSecretApi,
        table_ptr: *mut GHashTable,
        scan_bytes: &mut usize,
    ) -> Result<(), LinuxError> {
        if table_ptr.is_null() {
            return Ok(());
        }
        if let Some(foreach) = api.g_hash_table_foreach {
            unsafe extern "C" fn charge_cb(
                key: *mut c_void,
                value: *mut c_void,
                user_data: *mut c_void,
            ) {
                // SAFETY: `user_data` is a `*mut usize` accumulation
                // cell owned by the caller for the duration of the call.
                let total = unsafe { &mut *user_data.cast::<usize>() };
                *total = total
                    .saturating_add(cstr_len(key.cast::<c_char>()))
                    .saturating_add(cstr_len(value.cast::<c_char>()));
            }
            let mut total: usize = 0;
            // SAFETY: `table_ptr` is a valid `GHashTable*`; the
            // callback only measures borrowed C strings.
            unsafe {
                foreach(
                    table_ptr,
                    Some(charge_cb),
                    std::ptr::addr_of_mut!(total).cast::<c_void>(),
                )
            };
            return charge_scan_bytes(scan_bytes, total);
        }
        for key in [c"service", c"account", c"xdg:schema"] {
            // SAFETY: static key; value borrowed from the table.
            let value_ptr =
                unsafe { (api.g_hash_table_lookup)(table_ptr, key.as_ptr().cast::<c_void>()) }
                    .cast::<c_char>();
            charge_scan_bytes(scan_bytes, cstr_len(key.as_ptr()))?;
            if !value_ptr.is_null() {
                charge_scan_bytes(scan_bytes, cstr_len(value_ptr))?;
            }
        }
        Ok(())
    }

    fn collection_item_ptrs(items: &GListGuard<'_>) -> Result<Vec<*mut c_void>, LinuxError> {
        let mut out = Vec::new();
        let mut cur = items.ptr;
        while !cur.is_null() {
            // Charge the item BEFORE collecting it: a collection
            // with more than MAX_SCAN_ITEMS items fails closed
            // instead of materializing an unbounded pointer Vec.
            if out.len() >= MAX_SCAN_ITEMS {
                return Err(LinuxError::LimitExceeded(
                    "secret scan item budget exceeded",
                ));
            }
            // SAFETY: `cur` is a valid `GList` node.
            out.push(unsafe { (*cur).data });
            // SAFETY: advance to the next node.
            cur = unsafe { (*cur).next };
        }
        Ok(out)
    }

    /// Schema-verified items from ONE `secret_password_searchv_sync`
    /// call: the owning `GListGuard` keeps every item alive (each
    /// element is ref'd by the guard's free), and `items` holds the
    /// exact `SecretRetrievable*` pointers whose attributes were
    /// verified. Callers read/delete secrets from THESE items only —
    /// never through a second password-API lookup/clear that could
    /// return a different item (the file backend ignores the schema
    /// filter and its ordering need not match the search result).
    struct UnscopedMatches<'a> {
        _list: GListGuard<'a>,
        items: Vec<*mut c_void>,
    }

    /// Whether `item` is a real `SecretItem` (`SECRET_TYPE_ITEM`),
    /// via `g_type_check_instance_is_a(item, secret_item_get_type())`.
    /// `None` when either symbol is unavailable (type unproven —
    /// callers must not treat the item as a `SecretItem`). File
    /// backend `SecretFileItem`s are `SecretRetrievable`s but return
    /// `Some(false)` here.
    fn is_secret_item(api: &LibSecretApi, item: *mut c_void) -> Option<bool> {
        let (get_type, check_is_a) = (api.secret_item_get_type?, api.g_type_check_instance_is_a?);
        // SAFETY: `item` is a live GObject kept alive by the search
        // list guard for the duration of the scan.
        let item_type = unsafe { get_type() };
        if item_type == 0 {
            return Some(false);
        }
        // SAFETY: `item` is a live GObject; `item_type` is a valid GType.
        Some(unsafe { check_is_a(item, item_type) } != 0)
    }

    /// Searches with the exact service/account attributes and
    /// collects every item whose `xdg:schema` equals
    /// [`GENERIC_SCHEMA_NAME`] and whose service/account attributes
    /// match byte-exactly, charging ALL inspected attribute
    /// key+value bytes (via [`charge_all_table_attrs`] plus the
    /// per-key charges below) against `scan_bytes`. Bounded by
    /// `MAX_SCAN_ITEMS` checked incrementally per item. With
    /// `first_only`, stops at the first verified item.
    #[allow(clippy::too_many_arguments)]
    fn unscoped_find_verified(
        api: &'static LibSecretApi,
        service: &str,
        account: &str,
        cancellable_ptr: *mut c_void,
        scan_bytes: &mut usize,
        first_only: bool,
    ) -> Result<UnscopedMatches<'static>, LinuxError> {
        let c_service =
            CString::new(service).map_err(|_| LinuxError::InvalidInput("NUL in service"))?;
        let c_account =
            CString::new(account).map_err(|_| LinuxError::InvalidInput("NUL in account"))?;
        let attrs = build_attrs(api, Some(&c_service), Some(&c_account))?;
        let mut err_ptr: *mut GError = ptr::null_mut();
        // SAFETY: schema/attrs/cancellable valid across the call.
        let list = unsafe {
            (api.secret_password_searchv_sync)(
                api.schema,
                attrs.ptr,
                SECRET_SEARCH_ALL,
                cancellable_ptr,
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let list_guard = GListGuard { api, ptr: list };
        if !err_guard.ptr.is_null() {
            return Err(map_gerror(api, "secret search failed", err_guard.ptr));
        }
        let mut items: Vec<*mut c_void> = Vec::new();
        let mut scanned: usize = 0;
        let mut cur = list_guard.ptr;
        while !cur.is_null() {
            scanned += 1;
            if scanned > MAX_SCAN_ITEMS {
                return Err(LinuxError::LimitExceeded(
                    "secret scan item budget exceeded",
                ));
            }
            // SAFETY: `cur` is a valid `GList` node whose `data` is
            // a `SecretRetrievable*`.
            let item = unsafe { (*cur).data };
            // SAFETY: advance before any early return below.
            cur = unsafe { (*cur).next };
            if item.is_null() {
                continue;
            }
            let item_attrs = unsafe { (api.secret_retrievable_get_attributes)(item) };
            let item_attrs_guard = HashTableGuard {
                api,
                ptr: item_attrs,
            };
            if item_attrs_guard.ptr.is_null() {
                continue;
            }
            // Charge EVERY attribute key+value byte of this item
            // (including the `xdg:schema` name/value) before copying
            // or comparing anything.
            charge_all_table_attrs(api, item_attrs_guard.ptr, scan_bytes)?;
            // Byte-exact comparison charging the inspected key+value
            // bytes of each looked-up attribute (schema included).
            let attr_equals = |key: &CStr,
                               want: &[u8],
                               scan_bytes: &mut usize|
             -> Result<bool, LinuxError> {
                // SAFETY: static key; values are borrowed
                // NUL-terminated strings owned by the table.
                let value_ptr = unsafe {
                    (api.g_hash_table_lookup)(item_attrs_guard.ptr, key.as_ptr().cast::<c_void>())
                }
                .cast::<c_char>();
                charge_scan_bytes(
                    scan_bytes,
                    cstr_len(key.as_ptr()).saturating_add(cstr_len(value_ptr)),
                )?;
                Ok(!value_ptr.is_null() && unsafe { CStr::from_ptr(value_ptr) }.to_bytes() == want)
            };
            // Evaluate ALL THREE attributes (no short-circuit) so
            // every inspected item is charged consistently.
            let schema_matches =
                attr_equals(c"xdg:schema", GENERIC_SCHEMA_NAME.as_bytes(), scan_bytes)?;
            let service_matches = attr_equals(c"service", service.as_bytes(), scan_bytes)?;
            let account_matches = attr_equals(c"account", account.as_bytes(), scan_bytes)?;
            if schema_matches && service_matches && account_matches {
                items.push(item);
                if first_only {
                    break;
                }
            }
        }
        Ok(UnscopedMatches {
            _list: list_guard,
            items,
        })
    }

    /// Copies the bytes of an owned `SecretValue*` (already guarded
    /// by the caller) into a [`Zeroizing`] buffer, enforcing
    /// [`MAX_SECRET_BYTES`] before copying.
    fn copy_secret_value(
        api: &LibSecretApi,
        val_ptr: *mut SecretValue,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
        let val_get = api.secret_value_get.ok_or(LinuxError::Unavailable(
            "binary secret values require libsecret >= 0.19",
        ))?;
        let mut len: usize = 0;
        // SAFETY: `val_ptr` is a valid `SecretValue*`.
        let bytes_ptr = unsafe { val_get(val_ptr, &raw mut len) };
        if len > MAX_SECRET_BYTES {
            return Err(LinuxError::LimitExceeded("secret exceeds 1 MiB"));
        }
        if bytes_ptr.is_null() {
            return Ok(Some(Zeroizing::new(Vec::new())));
        }
        // SAFETY: `secret_value_get` returns `len` valid bytes.
        let slice = unsafe { std::slice::from_raw_parts(bytes_ptr.cast::<u8>(), len) };
        Ok(Some(Zeroizing::new(slice.to_vec())))
    }

    /// Unscoped lookup: searches ONCE, schema-verifies the returned
    /// items, and reads the secret DIRECTLY from the exact verified
    /// `SecretRetrievable` item (`secret_retrievable_retrieve_secret_sync`,
    /// falling back to `secret_item_load_secret_sync` +
    /// `secret_item_get_secret` on the SAME item). There is no second
    /// password-API lookup, so a foreign-schema item sharing
    /// service/account — or a backend reordering between search and
    /// lookup — can never cause a different item's secret to be
    /// returned. Works on both the D-Bus and file backends (both
    /// return `SecretItem`s from the search). Bounded by the caller's
    /// cancellable timeout and `MAX_SECRET_BYTES` (checked before
    /// copying) and by `MAX_SCAN_BYTES`/`MAX_SCAN_ITEMS` during the
    /// schema-verification scan.
    fn get_secret_unscoped(
        api: &'static LibSecretApi,
        service: &str,
        account: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
        let cancellable = CancellableGuard::new(api, timeout)?;
        let mut scan_bytes: usize = 0;
        let matches = unscoped_find_verified(
            api,
            service,
            account,
            cancellable.as_ptr(),
            &mut scan_bytes,
            true,
        )?;
        let Some(&item) = matches.items.first() else {
            return Ok(None);
        };
        // Read from THE verified item (kept alive by `matches`).
        if let Some(retrieve) = api.secret_retrievable_retrieve_secret_sync {
            let mut err_ptr: *mut GError = ptr::null_mut();
            // SAFETY: `item` is a live verified `SecretRetrievable*`.
            let val = unsafe { retrieve(item, cancellable.as_ptr(), &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            let val_guard = SecretValueGuard { api, ptr: val };
            if val_guard.ptr.is_null() {
                if err_guard.ptr.is_null() {
                    return Ok(None);
                }
                return Err(map_gerror(api, "secret lookup failed", err_guard.ptr));
            }
            return copy_secret_value(api, val_guard.ptr);
        }
        // Older libsecret without the retrieve symbol: load + read
        // the secret from the SAME verified item.
        if let (Some(load_secret), Some(get_secret)) =
            (api.secret_item_load_secret_sync, api.secret_item_get_secret)
        {
            let mut err_ptr: *mut GError = ptr::null_mut();
            // SAFETY: `item` is a live verified `SecretItem*`.
            let loaded = unsafe { load_secret(item, cancellable.as_ptr(), &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            if !err_guard.ptr.is_null() {
                return Err(map_gerror(api, "secret lookup failed", err_guard.ptr));
            }
            if loaded == 0 {
                return Ok(None);
            }
            // SAFETY: one-argument accessor per `secret-item.h`; the
            // returned `SecretValue` is transfer-full.
            let val = unsafe { get_secret(item) };
            let val_guard = SecretValueGuard { api, ptr: val };
            if val_guard.ptr.is_null() {
                return Ok(None);
            }
            return copy_secret_value(api, val_guard.ptr);
        }
        Err(LinuxError::Unavailable(
            "unscoped lookup requires secret_retrievable_retrieve_secret_sync",
        ))
    }

    /// Unscoped removal: searches ONCE and schema-verifies the
    /// returned items, then deletes ONLY items proven to be real
    /// `SecretItem`s (`g_type_check_instance_is_a` against
    /// `secret_item_get_type()`), each EXACTLY via
    /// `secret_item_delete_sync`.
    ///
    /// Fail closed on any non-`SecretItem` match (including
    /// type-unproven items): the file backend's `SecretFileItem`s
    /// cannot be deleted by exact item, and an attribute-based
    /// `secret_password_clearv_sync` cannot atomically enforce
    /// schema filtering there — it opens a scan-to-delete race
    /// against concurrent foreign-schema items sharing
    /// `(service, account)`. Such a backend/match yields
    /// `Unavailable` before ANY item is deleted, never a fallback
    /// clear.
    ///
    /// Bounded by the caller's cancellable timeout and by
    /// `MAX_SCAN_BYTES`/`MAX_SCAN_ITEMS` during verification.
    fn remove_secret_unscoped(
        api: &'static LibSecretApi,
        service: &str,
        account: &str,
        timeout: Option<std::time::Duration>,
    ) -> Result<bool, LinuxError> {
        let cancellable = CancellableGuard::new(api, timeout)?;
        let mut scan_bytes: usize = 0;
        let matches = unscoped_find_verified(
            api,
            service,
            account,
            cancellable.as_ptr(),
            &mut scan_bytes,
            false,
        )?;
        if matches.items.is_empty() {
            return Ok(false);
        }
        // Partition verified matches by proven GType. ONLY proven
        // `SecretItem`s may be deleted, by exact item. Any proven
        // non-`SecretItem` (file-backend `SecretFileItem`) or
        // type-unproven (`None`) match fails closed BEFORE any
        // deletion — never fall back to an attribute clear.
        let mut secret_items: Vec<*mut c_void> = Vec::new();
        for &item in &matches.items {
            match is_secret_item(api, item) {
                Some(true) => secret_items.push(item),
                Some(false) | None => {
                    return Err(LinuxError::Unavailable(
                        "secret backend returned a non-SecretItem; refusing \
                         schema-unsafe attribute clear",
                    ));
                }
            }
        }
        let Some(delete_fn) = api.secret_item_delete_sync else {
            return Err(LinuxError::Unavailable(
                "unscoped removal requires secret_item_delete_sync",
            ));
        };
        let mut removed_any = false;
        for &item in &secret_items {
            let mut err_ptr: *mut GError = ptr::null_mut();
            // SAFETY: `item` is a live verified `SecretItem*`
            // (proven by `is_secret_item`) kept alive by
            // `matches` for the whole loop.
            let ok = unsafe { delete_fn(item, cancellable.as_ptr(), &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            if !err_guard.ptr.is_null() {
                return Err(map_gerror(api, "secret removal failed", err_guard.ptr));
            }
            removed_any |= ok != 0;
        }
        Ok(removed_any)
    }

    fn get_secret_in_collection(
        api: &'static LibSecretApi,
        service: &str,
        account: &str,
        selector: &CollectionSelector,
        timeout: Option<std::time::Duration>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
        let get_secret_fn = api.secret_item_get_secret.ok_or(LinuxError::Unavailable(
            "collection-scoped lookup requires secret_item_get_secret",
        ))?;
        let load_secret_fn = api
            .secret_item_load_secret_sync
            .ok_or(LinuxError::Unavailable(
                "collection-scoped lookup requires secret_item_load_secret_sync",
            ))?;
        let val_get = api.secret_value_get.ok_or(LinuxError::Unavailable(
            "binary secret values require libsecret >= 0.19",
        ))?;
        let cancellable = CancellableGuard::new(api, timeout)?;
        let ctx = collection_items(api, selector, cancellable.as_ptr())?;
        let mut scan_bytes: usize = 0;
        for item in collection_item_ptrs(&ctx.items)? {
            if item.is_null() || !item_matches(api, item, service, account, &mut scan_bytes)? {
                continue;
            }
            let mut err_ptr: *mut GError = ptr::null_mut();
            // SAFETY: `item` is a valid `SecretItem*` kept alive by `ctx`.
            let loaded = unsafe { load_secret_fn(item, cancellable.as_ptr(), &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            if !err_guard.ptr.is_null() {
                return Err(map_gerror(api, "secret lookup failed", err_guard.ptr));
            }
            if loaded == 0 {
                continue;
            }
            // SAFETY: one-argument accessor per `secret-item.h`; the
            // returned `SecretValue` is transfer-full and unref'd by the
            // guard after copying its bytes.
            let val = unsafe { get_secret_fn(item) };
            let val_guard = SecretValueGuard { api, ptr: val };
            if val_guard.ptr.is_null() {
                continue;
            }
            let mut len: usize = 0;
            // SAFETY: `val_guard.ptr` is a valid `SecretValue*`.
            let bytes_ptr = unsafe { val_get(val_guard.ptr, &raw mut len) };
            if len > MAX_SECRET_BYTES {
                return Err(LinuxError::LimitExceeded("secret exceeds 1 MiB"));
            }
            if bytes_ptr.is_null() {
                return Ok(Some(Zeroizing::new(Vec::new())));
            }
            // SAFETY: `secret_value_get` returns `len` valid bytes.
            let slice = unsafe { std::slice::from_raw_parts(bytes_ptr.cast::<u8>(), len) };
            return Ok(Some(Zeroizing::new(slice.to_vec())));
        }
        Ok(None)
    }

    pub(super) fn get_secret(
        service: &str,
        account: &str,
        options: Option<&LookupOptions>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
        let api = require_api()?;
        let selector = parse_collection_selector(options.and_then(|o| o.collection.as_deref()))?;
        if selector != CollectionSelector::All {
            return get_secret_in_collection(
                api,
                service,
                account,
                &selector,
                lookup_timeout(options),
            );
        }
        // Unscoped: same password backend as save/list (see
        // `get_secret_unscoped`); explicit collection selection
        // above stays on the D-Bus item path.
        get_secret_unscoped(api, service, account, lookup_timeout(options))
    }

    pub(super) fn save_secret(
        service: &str,
        account: &str,
        secret: &[u8],
        options: Option<&SecretOptions>,
    ) -> Result<(), LinuxError> {
        let api = require_api()?;
        let c_service =
            CString::new(service).map_err(|_| LinuxError::InvalidInput("NUL in service"))?;
        let c_account =
            CString::new(account).map_err(|_| LinuxError::InvalidInput("NUL in account"))?;
        let label_text = options
            .and_then(|o| o.label.as_deref())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{service}:{account}"));
        let c_label =
            CString::new(label_text).map_err(|_| LinuxError::InvalidInput("NUL in label"))?;
        let c_collection = options
            .and_then(|o| o.collection.as_deref())
            .map(|c| CString::new(c).map_err(|_| LinuxError::InvalidInput("NUL in collection")))
            .transpose()?;
        let collection_ptr = c_collection.as_ref().map_or(ptr::null(), |c| c.as_ptr());
        let cancellable = CancellableGuard::new(
            api,
            options.map_or_else(
                || Some(std::time::Duration::from_millis(super::DEFAULT_TIMEOUT_MS)),
                SecretOptions::timeout_duration,
            ),
        )?;

        let attrs = build_attrs(api, Some(&c_service), Some(&c_account))?;
        let mut err_ptr: *mut GError = ptr::null_mut();

        if let (Some(store_bin), Some(val_new)) =
            (api.secret_password_storev_binary_sync, api.secret_value_new)
        {
            let len_isize = isize::try_from(secret.len())
                .map_err(|_| LinuxError::LimitExceeded("secret length overflow"))?;
            // SAFETY: `secret` is valid for `len_isize` bytes; `SecretValue` copies bytes.
            let val = unsafe {
                val_new(
                    secret.as_ptr().cast::<c_char>(),
                    len_isize,
                    c"application/octet-stream".as_ptr(),
                )
            };
            if val.is_null() {
                return Err(LinuxError::Unavailable("failed to allocate SecretValue"));
            }
            let val_guard = SecretValueGuard { api, ptr: val };
            // SAFETY: All pointers remain valid across synchronous call.
            let ok = unsafe {
                store_bin(
                    api.schema,
                    attrs.ptr,
                    collection_ptr,
                    c_label.as_ptr(),
                    val_guard.ptr,
                    cancellable.as_ptr(),
                    &raw mut err_ptr,
                )
            };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            map_store_error(api, "secret save failed", ok, err_guard.ptr)?;
            return Ok(());
        }

        // Fallback to NUL-terminated secret_password_storev_sync.
        if secret.contains(&0) {
            return Err(LinuxError::InvalidInput(
                "binary NUL bytes require libsecret >= 0.19 binary SecretValue support",
            ));
        }
        let mut secret_nul = Zeroizing::new(Vec::with_capacity(secret.len() + 1));
        secret_nul.extend_from_slice(secret);
        secret_nul.push(0);
        // SAFETY: All pointers remain valid across synchronous call; `secret_nul` is NUL-terminated.
        let ok = unsafe {
            (api.secret_password_storev_sync)(
                api.schema,
                attrs.ptr,
                collection_ptr,
                c_label.as_ptr(),
                secret_nul.as_ptr().cast::<c_char>(),
                cancellable.as_ptr(),
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        map_store_error(api, "secret save failed", ok, err_guard.ptr)?;
        Ok(())
    }

    pub(super) fn remove_secret(
        service: &str,
        account: &str,
        options: Option<&LookupOptions>,
    ) -> Result<bool, LinuxError> {
        let api = require_api()?;
        let selector = parse_collection_selector(options.and_then(|o| o.collection.as_deref()))?;
        if selector != CollectionSelector::All {
            return remove_secret_in_collection(
                api,
                service,
                account,
                &selector,
                lookup_timeout(options),
            );
        }
        // Unscoped: same password backend as save/get/list (see
        // `remove_secret_unscoped`).
        remove_secret_unscoped(api, service, account, lookup_timeout(options))
    }

    fn remove_secret_in_collection(
        api: &'static LibSecretApi,
        service: &str,
        account: &str,
        selector: &CollectionSelector,
        timeout: Option<std::time::Duration>,
    ) -> Result<bool, LinuxError> {
        let delete_fn = api.secret_item_delete_sync.ok_or(LinuxError::Unavailable(
            "collection-scoped removal requires secret_item_delete_sync",
        ))?;
        let cancellable = CancellableGuard::new(api, timeout)?;
        let ctx = collection_items(api, selector, cancellable.as_ptr())?;
        // The items list holds a reference to every matching item, so
        // deleting one item cannot invalidate the pointers collected
        // here while `ctx` is alive.
        let mut matches: Vec<*mut c_void> = Vec::new();
        let mut scan_bytes: usize = 0;
        for item in collection_item_ptrs(&ctx.items)? {
            if !item.is_null() && item_matches(api, item, service, account, &mut scan_bytes)? {
                matches.push(item);
            }
        }
        let mut removed_any = false;
        for item in matches {
            let mut err_ptr: *mut GError = ptr::null_mut();
            // SAFETY: `item` is a valid `SecretItem*` owned by `list`.
            let ok = unsafe { delete_fn(item, cancellable.as_ptr(), &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            if !err_guard.ptr.is_null() {
                return Err(map_gerror(api, "secret removal failed", err_guard.ptr));
            }
            removed_any |= ok != 0;
        }
        Ok(removed_any)
    }

    fn list_secrets_in_collection(
        api: &'static LibSecretApi,
        service: Option<&str>,
        selector: &CollectionSelector,
        timeout: Option<std::time::Duration>,
    ) -> Result<Vec<SecretEntry>, LinuxError> {
        let cancellable = CancellableGuard::new(api, timeout)?;
        let ctx = collection_items(api, selector, cancellable.as_ptr())?;
        let mut entries = Vec::new();
        let mut scan_bytes: usize = 0;
        for item in collection_item_ptrs(&ctx.items)? {
            if item.is_null() {
                continue;
            }
            // Only items whose `xdg:schema` matches the schema
            // `save_secret` writes are reported (fail-closed when
            // the schema cannot be verified).
            if !item_schema_matches(api, item, &mut scan_bytes)? {
                continue;
            }
            let (svc, acct) = item_service_account(api, item, &mut scan_bytes)?;
            let svc_str = svc.unwrap_or_default();
            if let Some(want) = service
                && svc_str != want
            {
                continue;
            }
            if entries.len() >= MAX_LIST_ENTRIES {
                return Err(LinuxError::LimitExceeded("secret listing exceeded limit"));
            }
            // SAFETY: `item` is a valid `SecretItem*` kept alive by `ctx`;
            // label/created/modified accessors return owned values
            // released by the guards below.
            let label_ptr = unsafe { (api.secret_retrievable_get_label)(item) };
            let label_guard = GStrGuard {
                api,
                ptr: label_ptr,
            };
            if !label_guard.ptr.is_null() {
                charge_scan_bytes(&mut scan_bytes, cstr_len(label_guard.ptr))?;
            }
            let label = if label_guard.ptr.is_null() {
                None
            } else {
                let text = unsafe { CStr::from_ptr(label_guard.ptr) }
                    .to_string_lossy()
                    .into_owned();
                if text.is_empty() { None } else { Some(text) }
            };
            let created_raw = unsafe { (api.secret_retrievable_get_created)(item) };
            let modified_raw = unsafe { (api.secret_retrievable_get_modified)(item) };
            entries.push(SecretEntry {
                service: svc_str,
                account: acct.unwrap_or_default(),
                label,
                created: (created_raw > 0).then_some(created_raw),
                modified: (modified_raw > 0).then_some(modified_raw),
            });
        }
        Ok(entries)
    }

    pub(super) fn list_secrets(
        service: Option<&str>,
        options: Option<&LookupOptions>,
    ) -> Result<Vec<SecretEntry>, LinuxError> {
        let api = require_api()?;
        let selector = parse_collection_selector(options.and_then(|o| o.collection.as_deref()))?;
        if selector != CollectionSelector::All {
            return list_secrets_in_collection(api, service, &selector, lookup_timeout(options));
        }
        let cancellable = CancellableGuard::new(api, lookup_timeout(options))?;
        let c_service = service
            .map(|s| CString::new(s).map_err(|_| LinuxError::InvalidInput("NUL in service")))
            .transpose()?;
        let attrs = build_attrs(api, c_service.as_ref(), None)?;
        let mut err_ptr: *mut GError = ptr::null_mut();

        // SAFETY: `api.schema` and `attrs.ptr` are valid across synchronous call.
        let list = unsafe {
            (api.secret_password_searchv_sync)(
                api.schema,
                attrs.ptr,
                SECRET_SEARCH_ALL,
                cancellable.as_ptr(),
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let list_guard = GListGuard { api, ptr: list };
        if !err_guard.ptr.is_null() {
            return Err(map_gerror(api, "secret search failed", err_guard.ptr));
        }

        let mut entries = Vec::new();
        let mut scan_bytes: usize = 0;
        let mut scanned: usize = 0;
        let mut cur = list_guard.ptr;
        while !cur.is_null() {
            // Bound BOTH the scanned item count and (below) every
            // copied label/attribute byte; fail closed instead of
            // materializing an unbounded listing.
            scanned += 1;
            if scanned > MAX_SCAN_ITEMS || entries.len() >= MAX_LIST_ENTRIES {
                return Err(LinuxError::LimitExceeded("secret listing exceeded limit"));
            }
            // SAFETY: `cur` is a valid `GList` node whose `data` is a `SecretRetrievable*`.
            let item = unsafe { (*cur).data };
            if !item.is_null() {
                let item_attrs = unsafe { (api.secret_retrievable_get_attributes)(item) };
                let item_attrs_guard = HashTableGuard {
                    api,
                    ptr: item_attrs,
                };
                // Charge EVERY inspected attribute key+value byte
                // (service/account/xdg:schema and any others present)
                // against MAX_SCAN_BYTES before any value is copied.
                if !item_attrs_guard.ptr.is_null() {
                    charge_all_table_attrs(api, item_attrs_guard.ptr, &mut scan_bytes)?;
                }
                let (svc_str, acct_str) = if item_attrs_guard.ptr.is_null() {
                    (String::new(), String::new())
                } else {
                    let s_ptr = unsafe {
                        (api.g_hash_table_lookup)(
                            item_attrs_guard.ptr,
                            c"service".as_ptr().cast::<c_void>(),
                        )
                    }
                    .cast::<c_char>();
                    let a_ptr = unsafe {
                        (api.g_hash_table_lookup)(
                            item_attrs_guard.ptr,
                            c"account".as_ptr().cast::<c_void>(),
                        )
                    }
                    .cast::<c_char>();
                    if !s_ptr.is_null() {
                        charge_scan_bytes(&mut scan_bytes, cstr_len(s_ptr))?;
                    }
                    if !a_ptr.is_null() {
                        charge_scan_bytes(&mut scan_bytes, cstr_len(a_ptr))?;
                    }
                    let svc_str = if s_ptr.is_null() {
                        String::new()
                    } else {
                        unsafe { CStr::from_ptr(s_ptr) }
                            .to_string_lossy()
                            .into_owned()
                    };
                    let acct_str = if a_ptr.is_null() {
                        String::new()
                    } else {
                        unsafe { CStr::from_ptr(a_ptr) }
                            .to_string_lossy()
                            .into_owned()
                    };
                    (svc_str, acct_str)
                };

                // Schema enforcement in Rust: only items whose
                // `xdg:schema` attribute equals the schema
                // `save_secret` writes are listed. The backend search
                // alone cannot be trusted (its file backend ignores
                // the schema); a missing/unreadable attribute fails
                // closed.
                let schema_matches = if item_attrs_guard.ptr.is_null() {
                    false
                } else {
                    // SAFETY: static key; values are borrowed
                    // NUL-terminated strings owned by the table.
                    let schema_ptr = unsafe {
                        (api.g_hash_table_lookup)(
                            item_attrs_guard.ptr,
                            c"xdg:schema".as_ptr().cast::<c_void>(),
                        )
                    }
                    .cast::<c_char>();
                    // Charge the schema key AND value (name) bytes
                    // being inspected against MAX_SCAN_BYTES.
                    charge_scan_bytes(
                        &mut scan_bytes,
                        cstr_len(c"xdg:schema".as_ptr()).saturating_add(cstr_len(schema_ptr)),
                    )?;
                    !schema_ptr.is_null()
                        && unsafe { CStr::from_ptr(schema_ptr) }
                            .to_str()
                            .is_ok_and(|s| s == GENERIC_SCHEMA_NAME)
                };
                if !schema_matches {
                    // SAFETY: `cur` is a valid `GList` node.
                    cur = unsafe { (*cur).next };
                    continue;
                }

                let label_ptr = unsafe { (api.secret_retrievable_get_label)(item) };
                let label_guard = GStrGuard {
                    api,
                    ptr: label_ptr,
                };
                if !label_guard.ptr.is_null() {
                    charge_scan_bytes(&mut scan_bytes, cstr_len(label_guard.ptr))?;
                }
                let label = if label_guard.ptr.is_null() {
                    None
                } else {
                    let text = unsafe { CStr::from_ptr(label_guard.ptr) }
                        .to_string_lossy()
                        .into_owned();
                    if text.is_empty() { None } else { Some(text) }
                };

                let created_raw = unsafe { (api.secret_retrievable_get_created)(item) };
                let modified_raw = unsafe { (api.secret_retrievable_get_modified)(item) };

                entries.push(SecretEntry {
                    service: svc_str,
                    account: acct_str,
                    label,
                    created: (created_raw > 0).then_some(created_raw),
                    modified: (modified_raw > 0).then_some(modified_raw),
                });
            }
            // SAFETY: `cur` is a valid `GList` node.
            cur = unsafe { (*cur).next };
        }
        Ok(entries)
    }

    #[cfg(test)]
    mod tests {
        use super::map_gerror_codes;
        use crate::linux::LinuxError;

        const GIO_QUARK: u32 = 111;
        const SECRET_QUARK: u32 = 222;

        #[test]
        fn probe_with_expired_deadline_returns_false_immediately() {
            // An already-expired deadline fails closed before any
            // library load / D-Bus round trip (the inner core maps
            // this to `LinuxError::Timeout`).
            let past = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(1))
                .unwrap_or_else(std::time::Instant::now);
            assert!(!super::probe_with_deadline(past));
            assert!(matches!(
                super::probe_with_deadline_inner(past),
                Err(LinuxError::Timeout(_))
            ));
        }

        #[test]
        fn env_only_session_check_never_touches_filesystem() {
            // R11-01: the warm-probe gate is env-only. A non-empty
            // XDG_RUNTIME_DIR counts even though no `bus` file is
            // stat'ed (the path need not exist at all).
            use super::has_dbus_session_env_only_from;

            assert!(has_dbus_session_env_only_from(
                Some("unix:path=/run/user/1000/bus"),
                None
            ));
            assert!(has_dbus_session_env_only_from(
                None,
                Some("/nonexistent-runtime-dir-xyz")
            ));
            assert!(has_dbus_session_env_only_from(
                Some("  "),
                Some("/run/user/1000")
            ));
            assert!(!has_dbus_session_env_only_from(None, None));
            assert!(!has_dbus_session_env_only_from(Some(""), Some("  ")));
        }

        #[test]
        fn shared_loader_is_singleton_and_spawned_at_most_once() {
            // R11-01: repeated cold probes reuse ONE shared loader
            // cell and spawn at most one loader thread per cell.
            // This test owns a FRESH `SharedLoaderState` (cold:
            // started=false, spawns=0) independent of the process-wide
            // singleton and of every sibling test, then proves
            // concurrent cold contention still claims exactly one
            // spawn on that cell.
            use super::SharedLoaderState;

            let state = std::sync::Arc::new(SharedLoaderState::new());
            assert_eq!(state.spawn_attempts(), 0, "fresh cell must be cold");
            assert!(!state.is_started(), "fresh cell must not be claimed");

            let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
            let mut handles = Vec::new();
            for _ in 0..4 {
                let cell = std::sync::Arc::clone(&state);
                let barrier = std::sync::Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    barrier.wait();
                    cell.ensure_loader()
                }));
            }
            for handle in handles {
                let result = handle.join().expect("contending loader thread panicked");
                assert!(result.is_ok(), "concurrent claim must succeed: {result:?}");
            }
            assert_eq!(
                state.spawn_attempts(),
                1,
                "concurrent cold claims must spawn exactly one loader thread"
            );
            assert!(state.is_started());

            let first = std::sync::Arc::clone(&state.loader);
            let second = std::sync::Arc::clone(&state.loader);
            assert!(
                std::sync::Arc::ptr_eq(&first, &second),
                "loader cell must be a singleton per instance"
            );

            for _ in 0..3 {
                state.ensure_loader().expect("repeat claim must succeed");
            }
            assert_eq!(
                state.spawn_attempts(),
                1,
                "repeated claims must spawn no further loader threads"
            );

            // The single loader publishes on this cell's condvar.
            let (lock, cv) = &*state.loader;
            let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while slot.is_none() && std::time::Instant::now() < deadline {
                let (guard, _) = cv
                    .wait_timeout(slot, std::time::Duration::from_millis(100))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                slot = guard;
            }
            assert!(
                slot.is_some(),
                "cold loader must eventually publish its result"
            );
        }

        #[test]
        fn failed_loader_spawn_does_not_poison_next_cold_probe() {
            // R12: a transient shared-loader spawn failure must
            // reset `started` under the loader mutex, store NO
            // permanent `Some(Err(..))`, and return a transient
            // error for this probe only — the next cold probe
            // retries spawning the single shared loader cleanly.
            // Runs on a FRESH isolated cell, so the forced failure is
            // always injectable regardless of test order (the old
            // process-global version silently returned early when a
            // sibling test had claimed the singleton first).
            use super::SharedLoaderState;

            let state = SharedLoaderState::new();
            assert_eq!(state.spawn_attempts(), 0, "fresh cell must be cold");
            assert!(!state.is_started(), "fresh cell must not be claimed");
            state.set_force_spawn_failure();
            let first = state.ensure_loader();
            assert!(
                matches!(
                    first,
                    Err(LinuxError::Unavailable(
                        "failed to spawn libsecret loader thread"
                    ))
                ),
                "forced spawn failure must be a transient Unavailable, got {first:?}"
            );
            assert!(!state.is_started(), "failed spawn must reset started=false");
            assert_eq!(state.spawn_attempts(), 1, "forced attempt must count once");
            {
                let (lock, _cv) = &*state.loader;
                let slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                assert!(
                    slot.is_none(),
                    "no permanent Some(Err(..)) may poison the shared slot"
                );
            }
            // Next cold probe retries cleanly (forced flag was
            // consumed) and the loader eventually publishes.
            let second = state.ensure_loader();
            assert!(second.is_ok(), "retry must claim the loader: {second:?}");
            assert!(state.is_started());
            assert_eq!(
                state.spawn_attempts(),
                2,
                "failed attempt + retry must each count one spawn attempt"
            );
            let (lock, cv) = &*state.loader;
            let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while slot.is_none() && std::time::Instant::now() < deadline {
                let (guard, _) = cv
                    .wait_timeout(slot, std::time::Duration::from_millis(100))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                slot = guard;
            }
            assert!(
                slot.is_some(),
                "retried loader must eventually publish its result"
            );
        }

        #[test]
        fn gio_domain_codes_map_by_number_only_inside_gio() {
            // G_IO_ERROR_PERMISSION_DENIED=14, CANCELLED=19, TIMED_OUT=24.
            assert!(matches!(
                map_gerror_codes(GIO_QUARK, 14, GIO_QUARK, SECRET_QUARK, "ctx"),
                LinuxError::PermissionDenied("ctx")
            ));
            assert!(matches!(
                map_gerror_codes(GIO_QUARK, 19, GIO_QUARK, SECRET_QUARK, "ctx"),
                LinuxError::Timeout("ctx")
            ));
            assert!(matches!(
                map_gerror_codes(GIO_QUARK, 24, GIO_QUARK, SECRET_QUARK, "ctx"),
                LinuxError::Timeout("ctx")
            ));
            assert!(matches!(
                map_gerror_codes(GIO_QUARK, 1, GIO_QUARK, SECRET_QUARK, "ctx"),
                LinuxError::NotFound
            ));
        }

        #[test]
        fn secret_domain_codes_map_by_number_only_inside_secret() {
            assert!(matches!(
                map_gerror_codes(SECRET_QUARK, 2, GIO_QUARK, SECRET_QUARK, "ctx"),
                LinuxError::PermissionDenied("secret collection is locked")
            ));
            assert!(matches!(
                map_gerror_codes(SECRET_QUARK, 3, GIO_QUARK, SECRET_QUARK, "ctx"),
                LinuxError::NotFound
            ));
        }

        #[test]
        fn unrelated_domain_never_gets_numeric_fallback() {
            for code in [1, 2, 14, 19, 24] {
                assert!(
                    matches!(
                        map_gerror_codes(999, code, GIO_QUARK, SECRET_QUARK, "ctx"),
                        LinuxError::Unavailable("ctx")
                    ),
                    "code {code} from an unrelated domain must not be interpreted"
                );
                // Cross-domain codes must not leak either way.
                assert!(matches!(
                    map_gerror_codes(SECRET_QUARK, 14, GIO_QUARK, SECRET_QUARK, "ctx"),
                    LinuxError::Unavailable("ctx")
                ));
                assert!(matches!(
                    map_gerror_codes(GIO_QUARK, 2, GIO_QUARK, SECRET_QUARK, "ctx"),
                    LinuxError::Unavailable("ctx")
                ));
            }
            // Zero (unloaded) quarks never match.
            assert!(matches!(
                map_gerror_codes(0, 14, 0, 0, "ctx"),
                LinuxError::Unavailable("ctx")
            ));
        }
    }
}
