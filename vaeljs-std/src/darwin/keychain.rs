//! macOS Keychain Services (`Security.framework` + `CoreFoundation.framework`)
//! via modern `SecItem*` APIs (`vael:darwin/keychain`).
//!
//! Uses `SecItemCopyMatching`, `SecItemAdd`, `SecItemUpdate`, and
//! `SecItemDelete` with RAII `CFRelease` guards and [`zeroize::Zeroizing`]
//! secret buffers. Zero extra crates.
//!
//! Secret zeroization notes: writes pass the caller's bytes to
//! `CFDataCreate` with the default allocator, which makes a
//! CoreFoundation-owned copy that CoreFoundation frees itself — the
//! Rust buffer is never aliased by the `CFData`, so there is no
//! double-free or use-after-free even if `SecItem*` retains the
//! `CFData`, and no assumption that the Security calls are purely
//! synchronous. Reads copy the framework-owned `CFData` into a
//! `Zeroizing` buffer; the framework's own `CFData` allocation cannot
//! be wiped by this crate and is simply released, so rust-side
//! zeroization does not extend to that buffer.

use zeroize::Zeroizing;

use super::DarwinError;

/// Maximum accepted `service`, `account`, `label`, `comment`, or `access_group`
/// length in bytes.
pub const MAX_IDENTIFIER_BYTES: usize = 1024;

/// Maximum secret payload size in bytes (`1 MiB`).
pub const MAX_SECRET_BYTES: usize = 1024 * 1024;

/// Maximum items returned by [`list_secrets`] or [`list_accounts`].
pub const MAX_LIST_ENTRIES: usize = 16_384;

/// Keychain accessibility class (`kSecAttrAccessible`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeychainAccessible {
    /// `kSecAttrAccessibleWhenUnlocked` — available only while the
    /// device is unlocked; may sync via iCloud Keychain where supported.
    WhenUnlocked,
    /// `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` — like
    /// `WhenUnlocked` but never migrates off this device. This is the
    /// default applied on save when no accessibility is requested.
    WhenUnlockedThisDeviceOnly,
    /// `kSecAttrAccessibleAfterFirstUnlock` — available after the first
    /// unlock since boot (background agents/daemons); may sync.
    AfterFirstUnlock,
    /// `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` — available
    /// after first unlock, bound to this device.
    AfterFirstUnlockThisDeviceOnly,
}

impl KeychainAccessible {
    /// Parses the JS-facing accessibility name.
    ///
    /// # Errors
    ///
    /// Returns [`DarwinError::InvalidInput`] for unknown names.
    pub fn parse(value: &str) -> Result<Self, DarwinError> {
        match value {
            "whenUnlocked" => Ok(Self::WhenUnlocked),
            "whenUnlockedThisDeviceOnly" => Ok(Self::WhenUnlockedThisDeviceOnly),
            "afterFirstUnlock" => Ok(Self::AfterFirstUnlock),
            "afterFirstUnlockThisDeviceOnly" => Ok(Self::AfterFirstUnlockThisDeviceOnly),
            _ => Err(DarwinError::InvalidInput("unknown keychain accessibility")),
        }
    }

    /// Returns the JS-facing accessibility name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WhenUnlocked => "whenUnlocked",
            Self::WhenUnlockedThisDeviceOnly => "whenUnlockedThisDeviceOnly",
            Self::AfterFirstUnlock => "afterFirstUnlock",
            Self::AfterFirstUnlockThisDeviceOnly => "afterFirstUnlockThisDeviceOnly",
        }
    }
}

/// Optional Keychain metadata attributes matching `@neotales/darwin-keychain`.
///
/// `label`/`comment` are save-only: passing them to lookup operations
/// (`get`/`remove`/`list`) is an [`DarwinError::InvalidInput`] error
/// rather than being silently ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeychainOptions {
    /// Human-readable item label (`kSecAttrLabel`). Save-only.
    pub label: Option<String>,
    /// Optional comment (`kSecAttrComment`). Save-only.
    pub comment: Option<String>,
    /// Optional Keychain access group (`kSecAttrAccessGroup`).
    ///
    /// Whenever `access_group` (or an explicit `accessible`) is present
    /// on ANY operation (`save`, `get`, `remove`, `list`,
    /// `list_accounts`), the operation sets
    /// `kSecUseDataProtectionKeychain = kCFBooleanTrue`: macOS silently
    /// strips `kSecAttrAccessGroup` on the legacy file-based keychain
    /// unless the data-protection keychain is selected, so an unscoped
    /// query could otherwise silently hit unscoped legacy items. The
    /// data-protection keychain requires a code-signed entitlement;
    /// unsigned processes fail with `errSecMissingEntitlement`
    /// (`-34018`), mapped to [`DarwinError::PermissionDenied`].
    pub access_group: Option<String>,
    /// Accessibility class (`kSecAttrAccessible`). On save, when
    /// omitted, [`KeychainAccessible::WhenUnlockedThisDeviceOnly`]
    /// is applied explicitly on add (and left unchanged on update).
    /// On `get`/`remove`/`list`/`list_accounts` it is accepted as a
    /// Data Protection keychain selector (see below), symmetrically
    /// with the options used for save.
    ///
    /// When explicitly specified, the operation also sets
    /// `kSecUseDataProtectionKeychain = true`, because macOS's legacy
    /// file-based keychain ignores accessibility classes. The
    /// data-protection keychain requires a code-signed entitlement on
    /// macOS; unsigned processes fail with `errSecMissingEntitlement`
    /// (`-34018`), mapped to [`DarwinError::PermissionDenied`]. When
    /// omitted (and no `access_group` is given), the legacy keychain
    /// is used (compatible with unsigned CLI processes) and the
    /// accessibility attribute is not enforced by macOS.
    pub accessible: Option<KeychainAccessible>,
}

/// Keychain generic password metadata returned by [`list_secrets`] (never
/// contains secret bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeychainItem {
    /// Service attribute (`kSecAttrService`).
    pub service: String,
    /// Account attribute (`kSecAttrAccount`).
    pub account: String,
    /// Optional label (`kSecAttrLabel`).
    pub label: Option<String>,
    /// Optional comment (`kSecAttrComment`).
    pub comment: Option<String>,
    /// Optional access group (`kSecAttrAccessGroup`).
    pub access_group: Option<String>,
}

/// Validates a Keychain attribute identifier.
///
/// # Errors
///
/// Returns [`DarwinError::InvalidInput`] if empty, oversized, or containing
/// NUL or ASCII control characters.
pub fn validate_identifier(value: &str) -> Result<(), DarwinError> {
    if value.is_empty() {
        return Err(DarwinError::InvalidInput("identifier must not be empty"));
    }
    if value.len() > MAX_IDENTIFIER_BYTES {
        return Err(DarwinError::InvalidInput("identifier exceeds max length"));
    }
    if value.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(DarwinError::InvalidInput(
            "identifier contains NUL or control characters",
        ));
    }
    Ok(())
}

/// Rejects save-only fields on lookup operations instead of silently
/// ignoring them. `label`/`comment` remain save-only, but
/// `accessible` is accepted on lookup operations as a Data
/// Protection keychain selector (mirroring `access_group`):
/// `uses_data_protection_keychain()` keys off it in the macOS
/// implementation on every operation, so the exact options used
/// for `save` work symmetrically for `get`/`remove`/`list`.
fn validate_lookup_options(options: Option<&KeychainOptions>) -> Result<(), DarwinError> {
    if let Some(opts) = options {
        if opts.label.is_some() || opts.comment.is_some() {
            return Err(DarwinError::InvalidInput(
                "label/comment options are only accepted by saveSecret",
            ));
        }
        if let Some(ref group) = opts.access_group {
            validate_identifier(group)?;
        }
    }
    Ok(())
}

fn validate_options(options: Option<&KeychainOptions>) -> Result<(), DarwinError> {
    if let Some(opts) = options {
        if let Some(ref label) = opts.label {
            validate_identifier(label)?;
        }
        if let Some(ref comment) = opts.comment {
            validate_identifier(comment)?;
        }
        if let Some(ref group) = opts.access_group {
            validate_identifier(group)?;
        }
    }
    Ok(())
}

/// Returns `true` when macOS Keychain Services is available on this host.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "macos")
}

/// Retrieves raw secret bytes for `(service, account)`, or `Ok(None)` if absent.
///
/// # Errors
///
/// Returns [`DarwinError::UnsupportedPlatform`] on non-macOS targets,
/// [`DarwinError::InvalidInput`] on invalid arguments, or [`DarwinError`] on
/// Keychain errors.
pub fn get_secret(
    service: &str,
    account: &str,
    options: Option<&KeychainOptions>,
) -> Result<Option<Zeroizing<Vec<u8>>>, DarwinError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    validate_lookup_options(options)?;

    #[cfg(target_os = "macos")]
    {
        macos_impl::get_secret(service, account, options)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Retrieves a UTF-8 secret string for `(service, account)`, or `Ok(None)` if
/// absent.
///
/// # Errors
///
/// Returns [`DarwinError::InvalidFormat`] if the stored secret is not valid
/// UTF-8, or any error from [`get_secret`].
pub fn get_secret_string(
    service: &str,
    account: &str,
    options: Option<&KeychainOptions>,
) -> Result<Option<Zeroizing<String>>, DarwinError> {
    let Some(bytes) = get_secret(service, account, options)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| DarwinError::InvalidFormat("keychain secret is not valid UTF-8"))?;
    Ok(Some(Zeroizing::new(text.to_owned())))
}

/// Saves or updates secret bytes for `(service, account)` in the macOS
/// Keychain.
///
/// # Errors
///
/// Returns [`DarwinError::UnsupportedPlatform`] on non-macOS targets,
/// [`DarwinError::InvalidInput`] / [`DarwinError::LimitExceeded`] on invalid
/// arguments or oversized secret, or [`DarwinError`] on Keychain errors.
pub fn save_secret(
    service: &str,
    account: &str,
    secret: &[u8],
    options: Option<&KeychainOptions>,
) -> Result<(), DarwinError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    validate_options(options)?;
    if secret.len() > MAX_SECRET_BYTES {
        return Err(DarwinError::LimitExceeded("secret payload exceeds 1 MiB"));
    }

    #[cfg(target_os = "macos")]
    {
        macos_impl::save_secret(service, account, secret, options)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = secret;
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Deletes the Keychain entry for `(service, account)`.
///
/// Returns `Ok(true)` if an item was removed, or `Ok(false)` if not found.
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid input, unsupported platform, or Keychain
/// failure.
pub fn remove_secret(
    service: &str,
    account: &str,
    options: Option<&KeychainOptions>,
) -> Result<bool, DarwinError> {
    validate_identifier(service)?;
    validate_identifier(account)?;
    validate_lookup_options(options)?;

    #[cfg(target_os = "macos")]
    {
        macos_impl::remove_secret(service, account, options)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Lists generic password metadata in the Keychain, optionally filtered by
/// `service`.
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid input, unsupported platform, or Keychain
/// failure.
pub fn list_secrets(
    service: Option<&str>,
    options: Option<&KeychainOptions>,
) -> Result<Vec<KeychainItem>, DarwinError> {
    if let Some(svc) = service {
        validate_identifier(svc)?;
    }
    validate_lookup_options(options)?;

    #[cfg(target_os = "macos")]
    {
        macos_impl::list_secrets(service, options)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(DarwinError::UnsupportedPlatform)
    }
}

/// Lists distinct account names stored under `service`.
///
/// # Errors
///
/// Returns [`DarwinError`] on invalid input, unsupported platform, or Keychain
/// failure.
pub fn list_accounts(
    service: &str,
    options: Option<&KeychainOptions>,
) -> Result<Vec<String>, DarwinError> {
    validate_identifier(service)?;
    validate_lookup_options(options)?;
    let items = list_secrets(Some(service), options)?;
    let mut seen = std::collections::HashSet::new();
    let mut accounts = Vec::new();
    for item in items {
        if !item.account.is_empty() && seen.insert(item.account.clone()) {
            accounts.push(item.account);
        }
    }
    Ok(accounts)
}

#[cfg(all(target_os = "macos", feature = "platform-facades"))]
#[allow(unsafe_code)]
pub(crate) fn current_euid() -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { geteuid() }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos_impl {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;

    use zeroize::Zeroizing;

    use super::{KeychainItem, KeychainOptions, MAX_LIST_ENTRIES, MAX_SECRET_BYTES};
    use crate::darwin::DarwinError;

    type CFTypeRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDataRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFIndex = isize;
    type CFTypeID = usize;
    type CFStringEncoding = u32;
    type Boolean = u8;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
    const ERR_SEC_SUCCESS: OSStatus = 0;
    const ERR_SEC_ITEM_NOT_FOUND: OSStatus = -25300;
    const ERR_SEC_DUPLICATE_ITEM: OSStatus = -25299;
    const ERR_SEC_AUTH_FAILED: OSStatus = -25293;
    const ERR_SEC_USER_CANCELED: OSStatus = -128;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: OSStatus = -25308;
    const ERR_SEC_MISSING_ENTITLEMENT: OSStatus = -34018;

    #[repr(transparent)]
    struct CfConstRef(CFTypeRef);
    // SAFETY: CoreFoundation / Security global constant CFTypeRefs are immutable process singletons.
    unsafe impl Sync for CfConstRef {}

    /// `CFDictionaryKeyCallBacks` layout (Apple `CFDictionary.h`):
    /// version + retain/release/copyDescription/equal/hash pointers
    /// (6 fields; `hash` returns a `CFHashCode`, i.e. `usize`).
    #[repr(C)]
    struct CfDictionaryKeyCallbacks {
        version: CFIndex,
        retain: Option<unsafe extern "C" fn(CFAllocatorRef, CFTypeRef) -> CFTypeRef>,
        release: Option<unsafe extern "C" fn(CFAllocatorRef, CFTypeRef)>,
        copy_description: Option<unsafe extern "C" fn(CFTypeRef) -> CFTypeRef>,
        equal: Option<unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> Boolean>,
        hash: Option<unsafe extern "C" fn(*const c_void) -> usize>,
    }

    /// `CFDictionaryValueCallBacks` layout (Apple `CFDictionary.h`):
    /// version + retain/release/copyDescription/equal pointers
    /// (5 fields — NO `hash` field, unlike the key callbacks).
    #[repr(C)]
    struct CfDictionaryValueCallbacks {
        version: CFIndex,
        retain: Option<unsafe extern "C" fn(CFAllocatorRef, CFTypeRef) -> CFTypeRef>,
        release: Option<unsafe extern "C" fn(CFAllocatorRef, CFTypeRef)>,
        copy_description: Option<unsafe extern "C" fn(CFTypeRef) -> CFTypeRef>,
        equal: Option<unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> Boolean>,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: CfDictionaryKeyCallbacks;
        static kCFTypeDictionaryValueCallBacks: CfDictionaryValueCallbacks;
        static kCFBooleanTrue: CfConstRef;

        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFStringGetTypeID() -> CFTypeID;
        fn CFDataGetTypeID() -> CFTypeID;
        fn CFDictionaryGetTypeID() -> CFTypeID;
        fn CFArrayGetTypeID() -> CFTypeID;

        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFDictionaryGetValueIfPresent(
            the_dict: CFDictionaryRef,
            key: CFTypeRef,
            value: *mut CFTypeRef,
        ) -> Boolean;

        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: CFIndex,
            encoding: CFStringEncoding,
            is_external_representation: Boolean,
        ) -> CFStringRef;
        fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
        fn CFStringGetMaximumSizeForEncoding(
            length: CFIndex,
            encoding: CFStringEncoding,
        ) -> CFIndex;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: CFIndex,
            encoding: CFStringEncoding,
        ) -> Boolean;

        fn CFDataCreate(allocator: CFAllocatorRef, bytes: *const u8, length: CFIndex) -> CFDataRef;
        fn CFDataGetLength(the_data: CFDataRef) -> CFIndex;
        fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;

        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CfConstRef;
        static kSecClassGenericPassword: CfConstRef;
        static kSecAttrService: CfConstRef;
        static kSecAttrAccount: CfConstRef;
        static kSecAttrLabel: CfConstRef;
        static kSecAttrComment: CfConstRef;
        static kSecAttrAccessGroup: CfConstRef;
        static kSecAttrAccessible: CfConstRef;
        static kSecAttrAccessibleWhenUnlocked: CfConstRef;
        static kSecAttrAccessibleWhenUnlockedThisDeviceOnly: CfConstRef;
        static kSecAttrAccessibleAfterFirstUnlock: CfConstRef;
        static kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly: CfConstRef;
        static kSecValueData: CfConstRef;
        static kSecReturnData: CfConstRef;
        static kSecReturnAttributes: CfConstRef;
        static kSecMatchLimit: CfConstRef;
        static kSecMatchLimitOne: CfConstRef;
        static kSecMatchLimitAll: CfConstRef;
        static kSecUseDataProtectionKeychain: CfConstRef;

        fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemAdd(attributes: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemUpdate(query: CFDictionaryRef, attributes_to_update: CFDictionaryRef)
        -> OSStatus;
        fn SecItemDelete(query: CFDictionaryRef) -> OSStatus;
    }

    /// RAII guard calling `CFRelease` on any non-null CoreFoundation reference.
    struct CfGuard(CFTypeRef);

    impl CfGuard {
        const fn new(ptr: CFTypeRef) -> Self {
            Self(ptr)
        }

        const fn as_ref(&self) -> CFTypeRef {
            self.0
        }
    }

    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned CoreFoundation object with +1 retain count.
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string(s: &str) -> Result<CfGuard, DarwinError> {
        let len = CFIndex::try_from(s.len())
            .map_err(|_| DarwinError::LimitExceeded("CFString length overflow"))?;
        // SAFETY: `s` bytes are valid UTF-8 for `len` bytes.
        let ptr = unsafe {
            CFStringCreateWithBytes(ptr::null(), s.as_ptr(), len, K_CF_STRING_ENCODING_UTF8, 0)
        };
        if ptr.is_null() {
            Err(DarwinError::System(std::io::Error::other(
                "CFStringCreateWithBytes failed",
            )))
        } else {
            Ok(CfGuard::new(ptr))
        }
    }

    /// Creates a `CFData` with the default allocator, which copies the
    /// bytes into CoreFoundation-owned storage. The Rust buffer is
    /// never handed to CoreFoundation by pointer, so CoreFoundation
    /// frees only its own copy on release: no use-after-free and no
    /// double-free even if `SecItem*` retains the `CFData` past the
    /// synchronous call, and no aliasing of any Rust-side `Zeroizing`
    /// buffer. (A `NULL` deallocator to `CFDataCreateWithBytesNoCopy`
    /// would instead select `kCFAllocatorNull` semantics incorrectly
    /// documented here previously — in fact `NULL` there means the
    /// default deallocator, which would free Rust's heap pointer.)
    fn cf_data_copy(bytes: &[u8]) -> Result<CfGuard, DarwinError> {
        let len = CFIndex::try_from(bytes.len())
            .map_err(|_| DarwinError::LimitExceeded("CFData length overflow"))?;
        // SAFETY: `bytes` is valid for `len` bytes during the call;
        // `CFDataCreate` copies them into CF-owned storage.
        let data_ptr = if bytes.is_empty() {
            // Non-null dangling pointer for the zero-length copy.
            ptr::NonNull::<u8>::dangling().as_ptr()
        } else {
            bytes.as_ptr()
        };
        let ptr = unsafe { CFDataCreate(ptr::null(), data_ptr, len) };
        if ptr.is_null() {
            Err(DarwinError::System(std::io::Error::other(
                "CFDataCreate failed",
            )))
        } else {
            Ok(CfGuard::new(ptr))
        }
    }

    /// Whether this operation must use the data-protection keychain.
    ///
    /// macOS silently strips `kSecAttrAccessGroup` on the legacy
    /// file-based keychain unless
    /// `kSecUseDataProtectionKeychain = kCFBooleanTrue` is set, so any
    /// scoped operation (`access_group` present) — and likewise any
    /// operation carrying an explicit accessibility class — must opt
    /// in explicitly or it would silently hit unscoped legacy items.
    /// The caller surfaces `-34018` (`errSecMissingEntitlement`) as
    /// [`DarwinError::PermissionDenied`] via [`map_os_status`].
    fn uses_data_protection_keychain(options: Option<&KeychainOptions>) -> bool {
        options.is_some_and(|o| o.access_group.is_some() || o.accessible.is_some())
    }

    fn accessible_value(accessible: super::KeychainAccessible) -> CFTypeRef {
        // SAFETY: `kSecAttrAccessible*` are immutable framework symbols.
        unsafe {
            match accessible {
                super::KeychainAccessible::WhenUnlocked => kSecAttrAccessibleWhenUnlocked.0,
                super::KeychainAccessible::WhenUnlockedThisDeviceOnly => {
                    kSecAttrAccessibleWhenUnlockedThisDeviceOnly.0
                }
                super::KeychainAccessible::AfterFirstUnlock => kSecAttrAccessibleAfterFirstUnlock.0,
                super::KeychainAccessible::AfterFirstUnlockThisDeviceOnly => {
                    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly.0
                }
            }
        }
    }

    fn build_dict(entries: &[(CFTypeRef, CFTypeRef)]) -> Result<CfGuard, DarwinError> {
        let mut keys = Vec::with_capacity(entries.len());
        let mut vals = Vec::with_capacity(entries.len());
        for &(k, v) in entries {
            keys.push(k);
            vals.push(v);
        }
        let count = CFIndex::try_from(entries.len())
            .map_err(|_| DarwinError::LimitExceeded("CFDictionary count overflow"))?;
        // SAFETY: `keys` and `vals` have `count` valid CoreFoundation pointers; callbacks are standard CFType callbacks.
        let dict = unsafe {
            CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                count,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast::<c_void>(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast::<c_void>(),
            )
        };
        if dict.is_null() {
            Err(DarwinError::System(std::io::Error::other(
                "CFDictionaryCreate failed",
            )))
        } else {
            Ok(CfGuard::new(dict))
        }
    }

    fn map_os_status(status: OSStatus) -> DarwinError {
        match status {
            ERR_SEC_ITEM_NOT_FOUND => DarwinError::NotFound,
            ERR_SEC_AUTH_FAILED => DarwinError::PermissionDenied("keychain authentication failed"),
            ERR_SEC_USER_CANCELED | ERR_SEC_INTERACTION_NOT_ALLOWED => {
                DarwinError::InteractionRequired
            }
            ERR_SEC_MISSING_ENTITLEMENT => DarwinError::PermissionDenied(
                "keychain data-protection keychain requires a code-signed entitlement",
            ),
            _ => DarwinError::System(std::io::Error::from_raw_os_error(status)),
        }
    }

    unsafe fn cf_string_to_rust(cf: CFTypeRef) -> Option<String> {
        if cf.is_null() || unsafe { CFGetTypeID(cf) != CFStringGetTypeID() } {
            return None;
        }
        let len = unsafe { CFStringGetLength(cf) };
        let max_size = unsafe { CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) };
        let buf_len = usize::try_from(max_size.checked_add(1)?)
            .ok()?
            .min(64 * 1024);
        let mut buf = vec![0u8; buf_len];
        let ok = unsafe {
            CFStringGetCString(
                cf,
                buf.as_mut_ptr().cast::<c_char>(),
                buf_len as CFIndex,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if ok == 0 {
            return None;
        }
        let cstr = unsafe { CStr::from_ptr(buf.as_ptr().cast::<c_char>()) };
        Some(cstr.to_string_lossy().into_owned())
    }

    unsafe fn dict_get_str(dict: CFDictionaryRef, key: CFTypeRef) -> Option<String> {
        let mut val: CFTypeRef = ptr::null();
        if unsafe { CFDictionaryGetValueIfPresent(dict, key, &raw mut val) } == 0 {
            return None;
        }
        unsafe { cf_string_to_rust(val) }
    }

    pub(super) fn get_secret(
        service: &str,
        account: &str,
        options: Option<&KeychainOptions>,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, DarwinError> {
        let cf_svc = cf_string(service)?;
        let cf_acct = cf_string(account)?;
        let cf_group = options
            .and_then(|o| o.access_group.as_deref())
            .map(cf_string)
            .transpose()?;

        // SAFETY: `kSec*` and `kCFBooleanTrue` are immutable framework symbols.
        let mut entries = unsafe {
            vec![
                (kSecClass.0, kSecClassGenericPassword.0),
                (kSecAttrService.0, cf_svc.as_ref()),
                (kSecAttrAccount.0, cf_acct.as_ref()),
                (kSecReturnData.0, kCFBooleanTrue.0),
                (kSecMatchLimit.0, kSecMatchLimitOne.0),
            ]
        };
        if let Some(ref grp) = cf_group {
            unsafe { entries.push((kSecAttrAccessGroup.0, grp.as_ref())) };
        }
        if uses_data_protection_keychain(options) {
            unsafe {
                entries.push((kSecUseDataProtectionKeychain.0, kCFBooleanTrue.0));
            }
        }
        let query = build_dict(&entries)?;
        let mut result: CFTypeRef = ptr::null();
        // SAFETY: `query` is valid CFDictionary; `result` receives +1 retained CFDataRef.
        let status = unsafe { SecItemCopyMatching(query.as_ref(), &raw mut result) };
        let res_guard = CfGuard::new(result);
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(None);
        }
        if status != ERR_SEC_SUCCESS {
            return Err(map_os_status(status));
        }
        if res_guard.as_ref().is_null()
            || unsafe { CFGetTypeID(res_guard.as_ref()) != CFDataGetTypeID() }
        {
            return Err(DarwinError::InvalidFormat("unexpected keychain data type"));
        }
        let len = unsafe { CFDataGetLength(res_guard.as_ref()) };
        let len_usize = usize::try_from(len)
            .map_err(|_| DarwinError::InvalidFormat("negative keychain data length"))?;
        if len_usize > MAX_SECRET_BYTES {
            return Err(DarwinError::LimitExceeded("keychain secret exceeds 1 MiB"));
        }
        if len_usize == 0 {
            return Ok(Some(Zeroizing::new(Vec::new())));
        }
        let ptr = unsafe { CFDataGetBytePtr(res_guard.as_ref()) };
        if ptr.is_null() {
            return Ok(Some(Zeroizing::new(Vec::new())));
        }
        // SAFETY: `CFDataGetBytePtr` points to `len_usize` valid bytes while `res_guard` is alive.
        // The framework-owned CFData buffer itself cannot be wiped by
        // this crate; only the Rust copy below is zeroized.
        let slice = unsafe { std::slice::from_raw_parts(ptr, len_usize) };
        Ok(Some(Zeroizing::new(slice.to_vec())))
    }

    pub(super) fn save_secret(
        service: &str,
        account: &str,
        secret: &[u8],
        options: Option<&KeychainOptions>,
    ) -> Result<(), DarwinError> {
        let cf_svc = cf_string(service)?;
        let cf_acct = cf_string(account)?;
        // `CFDataCreate` copies the bytes into CF-owned storage; the
        // caller's slice is never aliased (see `cf_data_copy`).
        let cf_secret = cf_data_copy(secret)?;
        let cf_label = options
            .and_then(|o| o.label.as_deref())
            .map(cf_string)
            .transpose()?;
        let cf_comment = options
            .and_then(|o| o.comment.as_deref())
            .map(cf_string)
            .transpose()?;
        let cf_group = options
            .and_then(|o| o.access_group.as_deref())
            .map(cf_string)
            .transpose()?;

        let mut add_entries = unsafe {
            vec![
                (kSecClass.0, kSecClassGenericPassword.0),
                (kSecAttrService.0, cf_svc.as_ref()),
                (kSecAttrAccount.0, cf_acct.as_ref()),
                (kSecValueData.0, cf_secret.as_ref()),
            ]
        };
        if let Some(ref lbl) = cf_label {
            unsafe { add_entries.push((kSecAttrLabel.0, lbl.as_ref())) };
        }
        if let Some(ref cmt) = cf_comment {
            unsafe { add_entries.push((kSecAttrComment.0, cmt.as_ref())) };
        }
        if let Some(ref grp) = cf_group {
            unsafe { add_entries.push((kSecAttrAccessGroup.0, grp.as_ref())) };
        }
        // Always write an explicit accessibility class on add; default
        // is device-only/unlocked (see `KeychainAccessible` docs).
        let accessible_on_add = options
            .and_then(|o| o.accessible)
            .unwrap_or(super::KeychainAccessible::WhenUnlockedThisDeviceOnly);
        unsafe {
            add_entries.push((kSecAttrAccessible.0, accessible_value(accessible_on_add)));
        }
        // Any scoped operation (access group or explicit
        // accessibility) opts into the data-protection keychain: the
        // legacy file keychain silently strips `kSecAttrAccessGroup`
        // and ignores `kSecAttrAccessible`. Default unscoped saves
        // stay on the legacy keychain so unsigned CLI processes keep
        // working.
        if uses_data_protection_keychain(options) {
            unsafe {
                add_entries.push((kSecUseDataProtectionKeychain.0, kCFBooleanTrue.0));
            }
        }
        let add_dict = build_dict(&add_entries)?;
        // SAFETY: `add_dict` is a valid CFDictionary.
        let status = unsafe { SecItemAdd(add_dict.as_ref(), ptr::null_mut()) };
        if status == ERR_SEC_SUCCESS {
            return Ok(());
        }
        if status != ERR_SEC_DUPLICATE_ITEM {
            return Err(map_os_status(status));
        }

        // Update existing item.
        let mut query_entries = unsafe {
            vec![
                (kSecClass.0, kSecClassGenericPassword.0),
                (kSecAttrService.0, cf_svc.as_ref()),
                (kSecAttrAccount.0, cf_acct.as_ref()),
            ]
        };
        if let Some(ref grp) = cf_group {
            unsafe { query_entries.push((kSecAttrAccessGroup.0, grp.as_ref())) };
        }
        if uses_data_protection_keychain(options) {
            unsafe {
                query_entries.push((kSecUseDataProtectionKeychain.0, kCFBooleanTrue.0));
            }
        }
        let query_dict = build_dict(&query_entries)?;

        let mut update_entries = unsafe { vec![(kSecValueData.0, cf_secret.as_ref())] };
        // Accessibility changes only when explicitly requested.
        if let Some(accessible) = options.and_then(|o| o.accessible) {
            unsafe {
                update_entries.push((kSecAttrAccessible.0, accessible_value(accessible)));
            }
        }
        if let Some(ref lbl) = cf_label {
            unsafe { update_entries.push((kSecAttrLabel.0, lbl.as_ref())) };
        }
        if let Some(ref cmt) = cf_comment {
            unsafe { update_entries.push((kSecAttrComment.0, cmt.as_ref())) };
        }
        let update_dict = build_dict(&update_entries)?;

        // SAFETY: Both dictionaries are valid CFDictionaries.
        let upd_status = unsafe { SecItemUpdate(query_dict.as_ref(), update_dict.as_ref()) };
        if upd_status == ERR_SEC_SUCCESS {
            Ok(())
        } else {
            Err(map_os_status(upd_status))
        }
    }

    pub(super) fn remove_secret(
        service: &str,
        account: &str,
        options: Option<&KeychainOptions>,
    ) -> Result<bool, DarwinError> {
        let cf_svc = cf_string(service)?;
        let cf_acct = cf_string(account)?;
        let cf_group = options
            .and_then(|o| o.access_group.as_deref())
            .map(cf_string)
            .transpose()?;

        let mut entries = unsafe {
            vec![
                (kSecClass.0, kSecClassGenericPassword.0),
                (kSecAttrService.0, cf_svc.as_ref()),
                (kSecAttrAccount.0, cf_acct.as_ref()),
            ]
        };
        if let Some(ref grp) = cf_group {
            unsafe { entries.push((kSecAttrAccessGroup.0, grp.as_ref())) };
        }
        if uses_data_protection_keychain(options) {
            unsafe {
                entries.push((kSecUseDataProtectionKeychain.0, kCFBooleanTrue.0));
            }
        }
        let query = build_dict(&entries)?;
        // SAFETY: `query` is a valid CFDictionary.
        let status = unsafe { SecItemDelete(query.as_ref()) };
        if status == ERR_SEC_SUCCESS {
            Ok(true)
        } else if status == ERR_SEC_ITEM_NOT_FOUND {
            Ok(false)
        } else {
            Err(map_os_status(status))
        }
    }

    pub(super) fn list_secrets(
        service: Option<&str>,
        options: Option<&KeychainOptions>,
    ) -> Result<Vec<KeychainItem>, DarwinError> {
        let cf_svc = service.map(cf_string).transpose()?;
        let cf_group = options
            .and_then(|o| o.access_group.as_deref())
            .map(cf_string)
            .transpose()?;

        let mut entries = unsafe {
            vec![
                (kSecClass.0, kSecClassGenericPassword.0),
                (kSecReturnAttributes.0, kCFBooleanTrue.0),
                (kSecMatchLimit.0, kSecMatchLimitAll.0),
            ]
        };
        if let Some(ref svc) = cf_svc {
            unsafe { entries.push((kSecAttrService.0, svc.as_ref())) };
        }
        if let Some(ref grp) = cf_group {
            unsafe { entries.push((kSecAttrAccessGroup.0, grp.as_ref())) };
        }
        if uses_data_protection_keychain(options) {
            unsafe {
                entries.push((kSecUseDataProtectionKeychain.0, kCFBooleanTrue.0));
            }
        }
        let query = build_dict(&entries)?;
        let mut result: CFTypeRef = ptr::null();
        // SAFETY: `query` is a valid CFDictionary.
        let status = unsafe { SecItemCopyMatching(query.as_ref(), &raw mut result) };
        let res_guard = CfGuard::new(result);
        if status == ERR_SEC_ITEM_NOT_FOUND {
            return Ok(Vec::new());
        }
        if status != ERR_SEC_SUCCESS {
            return Err(map_os_status(status));
        }
        if res_guard.as_ref().is_null() {
            return Ok(Vec::new());
        }

        let mut items = Vec::new();
        let type_id = unsafe { CFGetTypeID(res_guard.as_ref()) };
        if unsafe { type_id == CFArrayGetTypeID() } {
            let count = unsafe { CFArrayGetCount(res_guard.as_ref()) };
            let count_usize = usize::try_from(count).unwrap_or(0);
            if count_usize > MAX_LIST_ENTRIES {
                return Err(DarwinError::LimitExceeded(
                    "keychain listing exceeded limit",
                ));
            }
            for idx in 0..count {
                let elem = unsafe { CFArrayGetValueAtIndex(res_guard.as_ref(), idx) };
                if !elem.is_null() && unsafe { CFGetTypeID(elem) == CFDictionaryGetTypeID() } {
                    items.push(unsafe { decode_item_dict(elem) });
                }
            }
        } else if unsafe { type_id == CFDictionaryGetTypeID() } {
            items.push(unsafe { decode_item_dict(res_guard.as_ref()) });
        }
        Ok(items)
    }

    unsafe fn decode_item_dict(dict: CFDictionaryRef) -> KeychainItem {
        KeychainItem {
            service: unsafe { dict_get_str(dict, kSecAttrService.0) }.unwrap_or_default(),
            account: unsafe { dict_get_str(dict, kSecAttrAccount.0) }.unwrap_or_default(),
            label: unsafe { dict_get_str(dict, kSecAttrLabel.0) },
            comment: unsafe { dict_get_str(dict, kSecAttrComment.0) },
            access_group: unsafe { dict_get_str(dict, kSecAttrAccessGroup.0) },
        }
    }
}
