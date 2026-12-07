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

/// Maximum accepted `service` or `account` identifier length in bytes.
pub const MAX_IDENTIFIER_BYTES: usize = 1024;

/// Maximum secret payload size in bytes (`1 MiB`).
pub const MAX_SECRET_BYTES: usize = 1024 * 1024;

/// Maximum entries returned by [`list_secrets`] or [`list_accounts`].
pub const MAX_LIST_ENTRIES: usize = 16_384;

/// Options controlling [`save_secret`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecretOptions {
    /// Human-readable label shown in keyring UIs (defaults to `"{service}:{account}"`).
    pub label: Option<String>,
    /// Target collection alias or D-Bus path (defaults to `"default"`).
    pub collection: Option<String>,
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

/// Returns `true` when `libsecret-1.so.0`, `libglib-2.0.so.0`, and an active
/// D-Bus session Secret Service are available on this Linux host.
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
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(target_os = "linux")]
    {
        linux_impl::get_secret(service, account)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(LinuxError::UnsupportedPlatform)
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
    let Some(bytes) = get_secret(service, account)? else {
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
            validate_identifier(label)?;
        }
        if let Some(ref coll) = opts.collection {
            validate_identifier(coll)?;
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
    validate_identifier(service)?;
    validate_identifier(account)?;

    #[cfg(target_os = "linux")]
    {
        linux_impl::remove_secret(service, account)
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
    if let Some(svc) = service {
        validate_identifier(svc)?;
    }

    #[cfg(target_os = "linux")]
    {
        linux_impl::list_secrets(service)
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
    validate_identifier(service)?;
    let entries = list_secrets(Some(service))?;
    let mut accounts = Vec::new();
    for entry in entries {
        if !entry.account.is_empty() && !accounts.contains(&entry.account) {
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
    use std::sync::OnceLock;

    use zeroize::Zeroizing;

    use super::{
        GENERIC_SCHEMA_NAME, MAX_LIST_ENTRIES, MAX_SECRET_BYTES, SecretEntry, SecretOptions,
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
        g_str_hash: HashFunc,
        g_str_equal: EqualFunc,
        // libsecret
        secret_password_lookupv_sync: unsafe extern "C" fn(
            *const SecretSchema,
            *mut GHashTable,
            *mut c_void,
            *mut *mut GError,
        ) -> *mut c_char,
        secret_password_storev_sync: unsafe extern "C" fn(
            *const SecretSchema,
            *mut GHashTable,
            *const c_char,
            *const c_char,
            *const c_char,
            *mut c_void,
            *mut *mut GError,
        ) -> c_int,
        secret_password_clearv_sync: unsafe extern "C" fn(
            *const SecretSchema,
            *mut GHashTable,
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
        secret_password_free: unsafe extern "C" fn(*mut c_char),
        secret_service_get_sync:
            unsafe extern "C" fn(c_int, *mut c_void, *mut *mut GError) -> *mut c_void,
        secret_retrievable_get_attributes: unsafe extern "C" fn(*mut c_void) -> *mut GHashTable,
        secret_retrievable_get_label: unsafe extern "C" fn(*mut c_void) -> *mut c_char,
        secret_retrievable_get_created: unsafe extern "C" fn(*mut c_void) -> u64,
        secret_retrievable_get_modified: unsafe extern "C" fn(*mut c_void) -> u64,
        // Optional binary SecretValue symbols (libsecret >= 0.19)
        secret_password_lookupv_binary_sync: Option<
            unsafe extern "C" fn(
                *const SecretSchema,
                *mut GHashTable,
                *mut c_void,
                *mut *mut GError,
            ) -> *mut SecretValue,
        >,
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
        // Singleton generic schema ("org.freedesktop.Secret.Generic")
        schema: *mut SecretSchema,
    }

    // SAFETY: GLib/libsecret functions invoked synchronously under valid D-Bus
    // connections are thread-safe to resolve once; schema is immutable after init.
    unsafe impl Send for LibSecretApi {}
    // SAFETY: See above.
    unsafe impl Sync for LibSecretApi {}

    static API: OnceLock<Option<LibSecretApi>> = OnceLock::new();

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
            let g_str_hash: HashFunc = sym(glib, c"g_str_hash")?;
            let g_str_equal: EqualFunc = sym(glib, c"g_str_equal")?;

            let secret_schema_newv: unsafe extern "C" fn(
                *const c_char,
                c_int,
                *mut GHashTable,
            ) -> *mut SecretSchema = sym(secret, c"secret_schema_newv")?;
            let secret_password_lookupv_sync = sym(secret, c"secret_password_lookupv_sync")?;
            let secret_password_storev_sync = sym(secret, c"secret_password_storev_sync")?;
            let secret_password_clearv_sync = sym(secret, c"secret_password_clearv_sync")?;
            let secret_password_searchv_sync = sym(secret, c"secret_password_searchv_sync")?;
            let secret_password_free = sym(secret, c"secret_password_free")?;
            let secret_service_get_sync = sym(secret, c"secret_service_get_sync")?;
            let secret_retrievable_get_attributes =
                sym(secret, c"secret_retrievable_get_attributes")?;
            let secret_retrievable_get_label = sym(secret, c"secret_retrievable_get_label")?;
            let secret_retrievable_get_created = sym(secret, c"secret_retrievable_get_created")?;
            let secret_retrievable_get_modified = sym(secret, c"secret_retrievable_get_modified")?;

            let secret_password_lookupv_binary_sync =
                sym(secret, c"secret_password_lookupv_binary_sync");
            let secret_password_storev_binary_sync =
                sym(secret, c"secret_password_storev_binary_sync");
            let secret_value_new = sym(secret, c"secret_value_new");
            let secret_value_get = sym(secret, c"secret_value_get");
            let secret_value_unref = sym(secret, c"secret_value_unref");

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
                g_str_hash,
                g_str_equal,
                secret_password_lookupv_sync,
                secret_password_storev_sync,
                secret_password_clearv_sync,
                secret_password_searchv_sync,
                secret_password_free,
                secret_service_get_sync,
                secret_retrievable_get_attributes,
                secret_retrievable_get_label,
                secret_retrievable_get_created,
                secret_retrievable_get_modified,
                secret_password_lookupv_binary_sync,
                secret_password_storev_binary_sync,
                secret_value_new,
                secret_value_get,
                secret_value_unref,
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

    struct PasswordGuard<'a> {
        api: &'a LibSecretApi,
        ptr: *mut c_char,
    }

    impl Drop for PasswordGuard<'_> {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was returned by `secret_password_lookupv_sync`.
                unsafe { (self.api.secret_password_free)(self.ptr) };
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

    fn require_api() -> Result<&'static LibSecretApi, LinuxError> {
        if !has_dbus_session() {
            return Err(LinuxError::Unavailable(
                "D-Bus session bus is not available",
            ));
        }
        load_api().ok_or(LinuxError::Unavailable("libsecret-1.so.0 is not available"))
    }

    pub(super) fn is_available() -> bool {
        if !has_dbus_session() {
            return false;
        }
        let Some(api) = load_api() else {
            return false;
        };
        let mut err_ptr: *mut GError = ptr::null_mut();
        // SAFETY: `SECRET_SERVICE_NONE = 0` checks whether the service proxy can be acquired.
        let svc = unsafe { (api.secret_service_get_sync)(0, ptr::null_mut(), &raw mut err_ptr) };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let svc_guard = GObjectGuard { api, ptr: svc };
        err_guard.ptr.is_null() && !svc_guard.ptr.is_null()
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

    fn map_gerror(context: &'static str, err: *mut GError) -> LinuxError {
        if err.is_null() {
            return LinuxError::Unavailable(context);
        }
        // SAFETY: `err` is non-null `GError*`. Do not echo `message` in case it embeds input.
        let code = unsafe { (*err).code };
        // SECRET_ERROR_IS_LOCKED = 2, G_IO_ERROR_PERMISSION_DENIED = 14
        if code == 2 || code == 14 {
            LinuxError::PermissionDenied(context)
        } else {
            LinuxError::Unavailable(context)
        }
    }

    pub(super) fn get_secret(
        service: &str,
        account: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, LinuxError> {
        let api = require_api()?;
        let c_service =
            CString::new(service).map_err(|_| LinuxError::InvalidInput("NUL in service"))?;
        let c_account =
            CString::new(account).map_err(|_| LinuxError::InvalidInput("NUL in account"))?;
        let attrs = build_attrs(api, Some(&c_service), Some(&c_account))?;

        let mut err_ptr: *mut GError = ptr::null_mut();

        if let (Some(lookup_bin), Some(val_get)) = (
            api.secret_password_lookupv_binary_sync,
            api.secret_value_get,
        ) {
            // SAFETY: `api.schema` and `attrs.ptr` are valid; `err_ptr` is initialized.
            let val =
                unsafe { lookup_bin(api.schema, attrs.ptr, ptr::null_mut(), &raw mut err_ptr) };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            let val_guard = SecretValueGuard { api, ptr: val };
            if !err_guard.ptr.is_null() {
                return Err(map_gerror("secret lookup failed", err_guard.ptr));
            }
            if val_guard.ptr.is_null() {
                return Ok(None);
            }
            let mut len: usize = 0;
            // SAFETY: `val_guard.ptr` is valid `SecretValue*`.
            let bytes_ptr = unsafe { val_get(val_guard.ptr, &raw mut len) };
            if bytes_ptr.is_null() {
                return Ok(Some(Zeroizing::new(Vec::new())));
            }
            if len > MAX_SECRET_BYTES {
                return Err(LinuxError::LimitExceeded("secret exceeds 1 MiB"));
            }
            // SAFETY: `secret_value_get` returns `len` valid bytes.
            let slice = unsafe { std::slice::from_raw_parts(bytes_ptr.cast::<u8>(), len) };
            return Ok(Some(Zeroizing::new(slice.to_vec())));
        }

        // Fallback to C-string lookup on older libsecret.
        // SAFETY: `api.schema` and `attrs.ptr` are valid.
        let pw = unsafe {
            (api.secret_password_lookupv_sync)(
                api.schema,
                attrs.ptr,
                ptr::null_mut(),
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let pw_guard = PasswordGuard { api, ptr: pw };
        if !err_guard.ptr.is_null() {
            return Err(map_gerror("secret lookup failed", err_guard.ptr));
        }
        if pw_guard.ptr.is_null() {
            return Ok(None);
        }
        // SAFETY: `pw_guard.ptr` is NUL-terminated string owned by `secret_password_free`.
        let bytes = unsafe { CStr::from_ptr(pw_guard.ptr) }.to_bytes();
        if bytes.len() > MAX_SECRET_BYTES {
            return Err(LinuxError::LimitExceeded("secret exceeds 1 MiB"));
        }
        Ok(Some(Zeroizing::new(bytes.to_vec())))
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
                    ptr::null_mut(),
                    &raw mut err_ptr,
                )
            };
            let err_guard = ErrorGuard { api, ptr: err_ptr };
            if ok == 0 || !err_guard.ptr.is_null() {
                return Err(map_gerror("secret save failed", err_guard.ptr));
            }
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
                ptr::null_mut(),
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        if ok == 0 || !err_guard.ptr.is_null() {
            return Err(map_gerror("secret save failed", err_guard.ptr));
        }
        Ok(())
    }

    pub(super) fn remove_secret(service: &str, account: &str) -> Result<bool, LinuxError> {
        let api = require_api()?;
        let c_service =
            CString::new(service).map_err(|_| LinuxError::InvalidInput("NUL in service"))?;
        let c_account =
            CString::new(account).map_err(|_| LinuxError::InvalidInput("NUL in account"))?;
        let attrs = build_attrs(api, Some(&c_service), Some(&c_account))?;
        let mut err_ptr: *mut GError = ptr::null_mut();

        // SAFETY: `api.schema` and `attrs.ptr` are valid across synchronous call.
        let removed = unsafe {
            (api.secret_password_clearv_sync)(
                api.schema,
                attrs.ptr,
                ptr::null_mut(),
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        if !err_guard.ptr.is_null() {
            return Err(map_gerror("secret removal failed", err_guard.ptr));
        }
        Ok(removed != 0)
    }

    pub(super) fn list_secrets(service: Option<&str>) -> Result<Vec<SecretEntry>, LinuxError> {
        let api = require_api()?;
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
                ptr::null_mut(),
                &raw mut err_ptr,
            )
        };
        let err_guard = ErrorGuard { api, ptr: err_ptr };
        let list_guard = GListGuard { api, ptr: list };
        if !err_guard.ptr.is_null() {
            return Err(map_gerror("secret search failed", err_guard.ptr));
        }

        let mut entries = Vec::new();
        let mut cur = list_guard.ptr;
        while !cur.is_null() {
            if entries.len() >= MAX_LIST_ENTRIES {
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

                let label_ptr = unsafe { (api.secret_retrievable_get_label)(item) };
                let label_guard = GStrGuard {
                    api,
                    ptr: label_ptr,
                };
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
}
