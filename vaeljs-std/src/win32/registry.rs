//! Win32 Registry API core (`vael:win32/registry`).
//!
//! Wraps `advapi32.dll` registry functions (`RegOpenKeyExW`, `RegCreateKeyExW`,
//! `RegQueryValueExW`, `RegSetValueExW`, `RegDeleteValueW`, `RegDeleteKeyExW`,
//! `RegDeleteTreeW`, `RegEnumKeyExW`, `RegEnumValueW`, `RegQueryInfoKeyW`,
//! `RegCloseKey`) with an RAII [`RegistryKey`] handle guard and WOW64 registry
//! view selection, matching `@neotales/win-registry`.

use super::Win32Error;

/// Maximum single registry value payload size (`16 MiB`).
pub const MAX_REG_VALUE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum subkeys or values returned by an enumeration call.
pub const MAX_REG_ENUM_ENTRIES: usize = 65_536;
/// Maximum cumulative payload bytes across all values returned by a
/// single [`list_values`] enumeration call (`16 MiB`).
pub const MAX_REG_LIST_TOTAL_BYTES: usize = 16 * 1024 * 1024;
/// Maximum cumulative decoded subkey-name bytes across a single
/// subkey enumeration call (`4 MiB`), charged in addition to the
/// [`MAX_REG_ENUM_ENTRIES`] count cap.
pub const MAX_ENUM_NAME_BYTES: usize = 4 * 1024 * 1024;

/// Validates `REG_MULTI_SZ` items for writing: `REG_MULTI_SZ` is a
/// NUL-terminated string sequence terminated by an EMPTY string, so
/// an empty element cannot be represented (it would silently
/// truncate the list at that point). Empty elements are rejected.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] on an empty element.
pub fn validate_multi_sz_items(items: &[String]) -> Result<(), Win32Error> {
    if items.iter().any(|item| item.is_empty()) {
        return Err(Win32Error::InvalidArgument(
            "REG_MULTI_SZ elements must not be empty (empty string is the list terminator)"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Maximum elements in a `REG_MULTI_SZ` value, matching the
/// reader-side decode cap (`MAX_MULTI_SZ_ELEMENTS`, also
/// `MAX_MULTI_SZ_ENTRIES` in the JS bindings) so raw writes cannot
/// smuggle past the read limits.
pub const MAX_MULTI_SZ_ENTRIES: usize = 16_384;

/// Validates raw `REG_MULTI_SZ` UTF-16LE bytes for the raw-value
/// write path, so `set_value_raw` cannot bypass MULTI_SZ
/// validation: the byte length must be even, the data must end
/// with the empty-string terminator (a final NUL unit after the
/// last element's NUL, or the sole NUL unit for an empty list),
/// no element may be empty before that terminator (an
/// embedded empty element / double-NUL before the final
/// terminator would silently truncate the list), the element
/// count must not exceed [`MAX_MULTI_SZ_ENTRIES`], and every
/// UTF-16 unit sequence must be strictly valid (no lone
/// surrogates — `decode_utf16` must succeed for every element,
/// matching what the reader can decode).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] on any malformed input
/// and [`Win32Error::LimitExceeded`] when the element cap is
/// exceeded.
pub fn validate_raw_multi_sz_bytes(bytes: &[u8]) -> Result<(), Win32Error> {
    let invalid = |msg: &str| Win32Error::InvalidArgument(msg.to_owned());
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(invalid("odd byte length for REG_MULTI_SZ data"));
    }
    if chunks.is_empty() {
        return Err(invalid("REG_MULTI_SZ data must not be empty"));
    }
    let mut element_start = 0usize;
    let mut element_count: usize = 0;
    let mut terminated = false;
    for (idx, pair) in chunks.iter().enumerate() {
        if u16::from_le_bytes(*pair) != 0 {
            continue;
        }
        if idx == element_start {
            // Empty string: only valid as the FINAL terminator, at
            // the very last unit (covers the empty-list sole NUL).
            if idx != chunks.len() - 1 {
                return Err(invalid(
                    "REG_MULTI_SZ elements must not be empty (empty string is the list terminator)",
                ));
            }
            terminated = true;
            break;
        }
        element_count += 1;
        if element_count > MAX_MULTI_SZ_ENTRIES {
            return Err(Win32Error::LimitExceeded(
                "REG_MULTI_SZ element count exceeds limit".to_owned(),
            ));
        }
        // Strict UTF-16 validity for this element (lone surrogates
        // rejected; no lossy replacement on the write path).
        for decoded in std::char::decode_utf16(
            chunks[element_start..idx]
                .iter()
                .map(|p| u16::from_le_bytes(*p)),
        ) {
            if decoded.is_err() {
                return Err(invalid(
                    "REG_MULTI_SZ contains an unpaired UTF-16 surrogate",
                ));
            }
        }
        element_start = idx + 1;
    }
    if !terminated {
        return Err(invalid(
            "REG_MULTI_SZ data must end with the empty-string terminator",
        ));
    }
    Ok(())
}

/// Predefined Win32 registry root hives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootKey {
    /// `HKEY_CLASSES_ROOT` (`HKCR`).
    Hkcr,
    /// `HKEY_CURRENT_USER` (`HKCU`).
    Hkcu,
    /// `HKEY_LOCAL_MACHINE` (`HKLM`).
    Hklm,
    /// `HKEY_USERS` (`HKU`).
    Hku,
    /// `HKEY_PERFORMANCE_DATA` (`HKPD`).
    Hkpd,
    /// `HKEY_CURRENT_CONFIG` (`HKCC`).
    Hkcc,
}

impl RootKey {
    /// Parses either short (`"HKLM"`) or long (`"HKEY_LOCAL_MACHINE"`) root
    /// names case-insensitively.
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error::InvalidArgument`] if `name` is not a recognized root hive.
    pub fn parse(name: &str) -> Result<Self, Win32Error> {
        match name.to_ascii_uppercase().as_str() {
            "HKCR" | "HKEY_CLASSES_ROOT" => Ok(Self::Hkcr),
            "HKCU" | "HKEY_CURRENT_USER" => Ok(Self::Hkcu),
            "HKLM" | "HKEY_LOCAL_MACHINE" => Ok(Self::Hklm),
            "HKU" | "HKEY_USERS" => Ok(Self::Hku),
            "HKPD" | "HKEY_PERFORMANCE_DATA" => Ok(Self::Hkpd),
            "HKCC" | "HKEY_CURRENT_CONFIG" => Ok(Self::Hkcc),
            _ => Err(Win32Error::InvalidArgument(format!(
                "unknown registry root key '{name}'"
            ))),
        }
    }

    /// Returns the canonical short hive name (`"HKCR"`, `"HKCU"`, `"HKLM"`, ...).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hkcr => "HKCR",
            Self::Hkcu => "HKCU",
            Self::Hklm => "HKLM",
            Self::Hku => "HKU",
            Self::Hkpd => "HKPD",
            Self::Hkcc => "HKCC",
        }
    }

    #[cfg(target_os = "windows")]
    const fn to_hkey(self) -> windows_sys::Win32::System::Registry::HKEY {
        use windows_sys::Win32::System::Registry::{
            HKEY_CLASSES_ROOT, HKEY_CURRENT_CONFIG, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
            HKEY_PERFORMANCE_DATA, HKEY_USERS,
        };
        match self {
            Self::Hkcr => HKEY_CLASSES_ROOT,
            Self::Hkcu => HKEY_CURRENT_USER,
            Self::Hklm => HKEY_LOCAL_MACHINE,
            Self::Hku => HKEY_USERS,
            Self::Hkpd => HKEY_PERFORMANCE_DATA,
            Self::Hkcc => HKEY_CURRENT_CONFIG,
        }
    }
}

/// Access rights mask for opening or creating registry keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rights {
    /// `KEY_READ` (`0x20019`).
    #[default]
    Read,
    /// `KEY_WRITE` (`0x20006`).
    Write,
    /// `KEY_ALL_ACCESS` (`0xF003F`).
    AllAccess,
    /// Explicit raw Win32 `REGSAM` bitmask.
    Raw(u32),
}

impl Rights {
    /// Converts to the Win32 `REGSAM` bitmask.
    #[must_use]
    pub const fn to_sam(self) -> u32 {
        match self {
            Self::Read => 0x0002_0019,
            Self::Write => 0x0002_0006,
            Self::AllAccess => 0x000F_003F,
            Self::Raw(v) => v,
        }
    }
}

/// WOW64 registry redirection view (`KEY_WOW64_64KEY` / `KEY_WOW64_32KEY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wow64View {
    /// Process default registry view.
    #[default]
    Default,
    /// Explicit 64-bit registry view (`KEY_WOW64_64KEY`).
    View64,
    /// Explicit 32-bit registry view (`KEY_WOW64_32KEY`).
    View32,
}

impl Wow64View {
    /// Returns the WOW64 SAM flag bits (`0`, `0x0100`, or `0x0200`).
    #[must_use]
    pub const fn sam_flag(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::View64 => 0x0100,
            Self::View32 => 0x0200,
        }
    }
}

/// Registry value type discriminant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegType {
    /// `REG_SZ` (NUL-terminated UTF-16 string).
    Sz,
    /// `REG_EXPAND_SZ` (NUL-terminated UTF-16 string with unexpanded `%VAR%` references).
    ExpandSz,
    /// `REG_MULTI_SZ` (sequence of NUL-terminated UTF-16 strings terminated by empty string).
    MultiSz,
    /// `REG_BINARY` (raw bytes).
    Binary,
    /// `REG_DWORD` (32-bit little-endian unsigned integer).
    Dword,
    /// `REG_QWORD` (64-bit little-endian unsigned integer).
    Qword,
    /// Any other `REG_*` type, preserved verbatim (see [`RegValue::Raw`]).
    Raw,
}

/// Typed registry value payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValue {
    /// `REG_SZ` string.
    Sz(String),
    /// `REG_EXPAND_SZ` string.
    ExpandSz(String),
    /// `REG_MULTI_SZ` string array.
    MultiSz(Vec<String>),
    /// `REG_BINARY` byte array.
    Binary(Vec<u8>),
    /// `REG_DWORD` 32-bit unsigned integer.
    Dword(u32),
    /// `REG_QWORD` 64-bit unsigned integer.
    Qword(u64),
    /// Unrecognized `REG_*` type preserved byte-for-byte with its raw
    /// type code, so read-modify-write round-trips losslessly instead
    /// of mutating e.g. `REG_LINK` into `REG_BINARY`.
    Raw {
        /// Original `REG_VALUE_TYPE` code.
        raw_type: u32,
        /// Raw payload bytes.
        bytes: Vec<u8>,
    },
}

impl RegValue {
    /// Returns the corresponding [`RegType`].
    #[must_use]
    pub const fn reg_type(&self) -> RegType {
        match self {
            Self::Sz(_) => RegType::Sz,
            Self::ExpandSz(_) => RegType::ExpandSz,
            Self::MultiSz(_) => RegType::MultiSz,
            Self::Binary(_) => RegType::Binary,
            Self::Dword(_) => RegType::Dword,
            Self::Qword(_) => RegType::Qword,
            Self::Raw { .. } => RegType::Raw,
        }
    }

    /// Decoded in-memory byte size of this value: UTF-8 string lengths
    /// (`MultiSz` element lengths via
    /// [`super::decoded_multi_sz_utf8_len`]), binary payload length,
    /// or fixed scalar width. Listing budgets
    /// ([`MAX_REG_LIST_TOTAL_BYTES`]) charge this decoded size, NOT
    /// the raw registry byte size, because UTF-8 expansion can make
    /// the Rust representation larger than the raw UTF-16 payload.
    #[must_use]
    #[allow(dead_code)] // caller is Windows-only (`win_impl`)
    pub(crate) fn decoded_len(&self) -> usize {
        match self {
            Self::Sz(s) | Self::ExpandSz(s) => s.len(),
            Self::MultiSz(items) => super::decoded_multi_sz_utf8_len(items),
            Self::Binary(bytes) => bytes.len(),
            Self::Dword(_) => 4,
            Self::Qword(_) => 8,
            Self::Raw { bytes, .. } => bytes.len(),
        }
    }
}

/// Summary metadata returned by [`stat_key`] / [`RegistryKey::stat`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyStat {
    /// Number of immediate subkeys.
    pub subkey_count: u32,
    /// Number of values attached to the key.
    pub value_count: u32,
    /// Longest subkey name in UTF-16 code units (excluding NUL).
    pub max_subkey_len: u32,
    /// Longest value name in UTF-16 code units (excluding NUL).
    pub max_value_name_len: u32,
    /// Longest value payload in bytes.
    pub max_value_len: u32,
    /// Last modification time in Unix epoch milliseconds, if representable.
    pub last_written_unix_ms: Option<u64>,
}

/// Parsed registry path (`root` hive + `subkey`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryPath {
    /// Root hive (`HKLM`, `HKCU`, ...).
    pub root: RootKey,
    /// Subkey path relative to `root` (empty string refers to the root hive itself).
    pub subkey: String,
}

/// Parses a full registry path such as `"HKLM\\Software\\Vael"` or
/// `"HKEY_CURRENT_USER\\Environment"`.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if the path is empty, contains NUL
/// bytes, contains empty path segments (`"\\\\"`), or has an unknown root hive.
pub fn parse_registry_path(path: &str) -> Result<RegistryPath, Win32Error> {
    if path.is_empty() || path.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "registry path must be non-empty without NUL bytes".to_owned(),
        ));
    }
    let trimmed = path.trim_end_matches('\\');
    if trimmed.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "registry path must start with a root hive".to_owned(),
        ));
    }
    let (hive_str, subkey) = match trimmed.split_once('\\') {
        Some((h, rest)) => (h, rest),
        None => (trimmed, ""),
    };
    if subkey.starts_with('\\') || subkey.contains("\\\\") {
        return Err(Win32Error::InvalidArgument(
            "registry subkey must not contain empty path segments".to_owned(),
        ));
    }
    let root = RootKey::parse(hive_str)?;
    Ok(RegistryPath {
        root,
        subkey: subkey.to_owned(),
    })
}

/// Validates a registry subkey or value name (rejecting interior NULs).
pub(crate) fn validate_reg_component(label: &str, value: &str) -> Result<(), Win32Error> {
    if value.contains('\0') {
        return Err(Win32Error::InvalidArgument(format!(
            "{label} must not contain NUL bytes"
        )));
    }
    Ok(())
}

/// Returns `true` when running on Windows where Win32 Registry APIs are available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

/// RAII handle to an open Win32 registry key (`RegCloseKey` on drop).
#[derive(Debug)]
pub struct RegistryKey {
    #[cfg(target_os = "windows")]
    handle: windows_sys::Win32::System::Registry::HKEY,
    #[cfg(not(target_os = "windows"))]
    _private: (),
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
// SAFETY: Win32 `HKEY` handles are process-wide kernel handles valid across
// threads, and `RegCloseKey` may be called from any thread.
unsafe impl Send for RegistryKey {}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
// SAFETY: Win32 registry operations on an open `HKEY` are thread-safe.
unsafe impl Sync for RegistryKey {}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
impl Drop for RegistryKey {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` was opened by `RegOpenKeyExW` or `RegCreateKeyExW`.
            unsafe {
                windows_sys::Win32::System::Registry::RegCloseKey(self.handle);
            }
        }
    }
}

impl RegistryKey {
    /// Reads a value on this open key (`None` reads the `(Default)` value).
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] on non-Windows or Win32 failure.
    pub fn get_value(&self, name: Option<&str>) -> Result<Option<RegValue>, Win32Error> {
        if let Some(n) = name {
            validate_reg_component("value_name", n)?;
        }
        #[cfg(target_os = "windows")]
        {
            win_impl::query_value_handle(self.handle, name)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = name;
            Err(Win32Error::UnsupportedPlatform)
        }
    }

    /// Writes a typed value on this open key (`None` sets the `(Default)` value).
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] on non-Windows or Win32 failure.
    pub fn set_value(&self, name: Option<&str>, value: &RegValue) -> Result<(), Win32Error> {
        if let Some(n) = name {
            validate_reg_component("value_name", n)?;
        }
        #[cfg(target_os = "windows")]
        {
            win_impl::set_value_handle(self.handle, name, value)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (name, value);
            Err(Win32Error::UnsupportedPlatform)
        }
    }

    /// Deletes a named value on this open key (`None` deletes `(Default)`).
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] on non-Windows or Win32 failure.
    pub fn delete_value(&self, name: Option<&str>) -> Result<bool, Win32Error> {
        if let Some(n) = name {
            validate_reg_component("value_name", n)?;
        }
        #[cfg(target_os = "windows")]
        {
            win_impl::delete_value_handle(self.handle, name)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = name;
            Err(Win32Error::UnsupportedPlatform)
        }
    }

    /// Enumerates immediate subkey names on this open key.
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] on non-Windows or Win32 failure.
    pub fn list_keys(&self) -> Result<Vec<String>, Win32Error> {
        #[cfg(target_os = "windows")]
        {
            win_impl::enum_keys_handle(self.handle)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(Win32Error::UnsupportedPlatform)
        }
    }

    /// Enumerates all values `(name, value)` attached to this open key.
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] on non-Windows or Win32 failure.
    pub fn list_values(&self) -> Result<Vec<(String, RegValue)>, Win32Error> {
        #[cfg(target_os = "windows")]
        {
            win_impl::enum_values_handle(self.handle)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(Win32Error::UnsupportedPlatform)
        }
    }

    /// Queries subkey/value counts and metadata via `RegQueryInfoKeyW`.
    ///
    /// # Errors
    ///
    /// Returns [`Win32Error`] on non-Windows or Win32 failure.
    pub fn stat(&self) -> Result<KeyStat, Win32Error> {
        #[cfg(target_os = "windows")]
        {
            win_impl::stat_handle(self.handle)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(Win32Error::UnsupportedPlatform)
        }
    }
}

/// Opens an existing registry key with explicit access rights and WOW64 view.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows, [`Win32Error::NotFound`]
/// if missing, or [`Win32Error`] on validation/API error.
pub fn open_key(
    root: RootKey,
    subkey: &str,
    rights: Rights,
    view: Wow64View,
) -> Result<RegistryKey, Win32Error> {
    validate_reg_component("subkey", subkey)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::open_key(root, subkey, rights, view)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, rights, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Creates or opens a registry key, returning `(key, created_new)`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows or [`Win32Error`]
/// on validation/API error.
pub fn create_key(
    root: RootKey,
    subkey: &str,
    rights: Rights,
    view: Wow64View,
) -> Result<(RegistryKey, bool), Win32Error> {
    validate_reg_component("subkey", subkey)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::create_key(root, subkey, rights, view)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, rights, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Reads a single registry value, returning `Ok(None)` if the key or value does
/// not exist.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn get_value(
    root: RootKey,
    subkey: &str,
    name: Option<&str>,
    view: Wow64View,
) -> Result<Option<RegValue>, Win32Error> {
    validate_reg_component("subkey", subkey)?;
    if let Some(n) = name {
        validate_reg_component("value_name", n)?;
    }
    #[cfg(target_os = "windows")]
    {
        match win_impl::open_key(root, subkey, Rights::Read, view) {
            Ok(key) => key.get_value(name),
            Err(Win32Error::NotFound) => Ok(None),
            Err(err) => Err(err),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, name, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Creates/opens `subkey` and writes `value` under `name`.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn set_value(
    root: RootKey,
    subkey: &str,
    name: Option<&str>,
    value: &RegValue,
    view: Wow64View,
) -> Result<(), Win32Error> {
    validate_reg_component("subkey", subkey)?;
    if let Some(n) = name {
        validate_reg_component("value_name", n)?;
    }
    // Raw MULTI_SZ writes get the same validation as structured
    // writes (on every platform, before any registry access).
    if let RegValue::Raw { raw_type, bytes } = value
        && *raw_type == 7
    {
        validate_raw_multi_sz_bytes(bytes)?;
    }
    #[cfg(target_os = "windows")]
    {
        let (key, _) = win_impl::create_key(root, subkey, Rights::Write, view)?;
        key.set_value(name, value)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, name, value, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Deletes a named value from `subkey`. Returns `Ok(false)` if missing.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn delete_value(
    root: RootKey,
    subkey: &str,
    name: Option<&str>,
    view: Wow64View,
) -> Result<bool, Win32Error> {
    validate_reg_component("subkey", subkey)?;
    if let Some(n) = name {
        validate_reg_component("value_name", n)?;
    }
    #[cfg(target_os = "windows")]
    {
        match win_impl::open_key(root, subkey, Rights::Write, view) {
            Ok(key) => key.delete_value(name),
            Err(Win32Error::NotFound) => Ok(false),
            Err(err) => Err(err),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, name, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Deletes an empty registry subkey via `RegDeleteKeyExW`.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn delete_key(root: RootKey, subkey: &str, view: Wow64View) -> Result<bool, Win32Error> {
    validate_reg_component("subkey", subkey)?;
    if subkey.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "cannot delete root hive directly".to_owned(),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::delete_key(root, subkey, view)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Recursively deletes a registry subkey and all descendants via `RegDeleteTreeW`.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn delete_tree(root: RootKey, subkey: &str, view: Wow64View) -> Result<bool, Win32Error> {
    validate_reg_component("subkey", subkey)?;
    if subkey.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "cannot recursively delete root hive".to_owned(),
        ));
    }
    #[cfg(target_os = "windows")]
    {
        win_impl::delete_tree(root, subkey, view)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (root, subkey, view);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Lists immediate subkey names under `subkey`.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn list_keys(root: RootKey, subkey: &str, view: Wow64View) -> Result<Vec<String>, Win32Error> {
    let key = open_key(root, subkey, Rights::Read, view)?;
    key.list_keys()
}

/// Lists all values attached to `subkey`.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn list_values(
    root: RootKey,
    subkey: &str,
    view: Wow64View,
) -> Result<Vec<(String, RegValue)>, Win32Error> {
    let key = open_key(root, subkey, Rights::Read, view)?;
    key.list_values()
}

/// Queries metadata (`KeyStat`) for `subkey`.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows or validation/API error.
pub fn stat_key(root: RootKey, subkey: &str, view: Wow64View) -> Result<KeyStat, Win32Error> {
    let key = open_key(root, subkey, Rights::Read, view)?;
    key.stat()
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, FILETIME,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, REG_BINARY, REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, REG_DWORD,
        REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE, RegCreateKeyExW,
        RegDeleteKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW,
        RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
    };

    use super::{
        KeyStat, MAX_REG_ENUM_ENTRIES, MAX_REG_VALUE_BYTES, RegValue, RegistryKey, Rights, RootKey,
        Wow64View,
    };
    use crate::win32::{
        Win32Error, decode_multi_sz_bytes, decode_utf16_bytes_trimmed, filetime_to_unix_ms,
        to_wide_nul,
    };

    pub(super) fn open_key(
        root: RootKey,
        subkey: &str,
        rights: Rights,
        view: Wow64View,
    ) -> Result<RegistryKey, Win32Error> {
        let wide_sub = to_wide_nul(subkey)?;
        let mut hkey: HKEY = ptr::null_mut();
        let sam = rights.to_sam() | view.sam_flag();
        // SAFETY: `wide_sub` is NUL-terminated UTF-16 and `hkey` receives the opened handle.
        let status =
            unsafe { RegOpenKeyExW(root.to_hkey(), wide_sub.as_ptr(), 0, sam, &raw mut hkey) };
        if status != ERROR_SUCCESS {
            return Err(Win32Error::from_win32(status));
        }
        Ok(RegistryKey { handle: hkey })
    }

    pub(super) fn create_key(
        root: RootKey,
        subkey: &str,
        rights: Rights,
        view: Wow64View,
    ) -> Result<(RegistryKey, bool), Win32Error> {
        let wide_sub = to_wide_nul(subkey)?;
        let mut hkey: HKEY = ptr::null_mut();
        let mut disp: REG_CREATE_KEY_DISPOSITION = 0;
        let sam = rights.to_sam() | view.sam_flag();
        // SAFETY: `wide_sub` is NUL-terminated UTF-16; `hkey` and `disp` are valid out-pointers.
        let status = unsafe {
            RegCreateKeyExW(
                root.to_hkey(),
                wide_sub.as_ptr(),
                0,
                ptr::null(),
                0,
                sam,
                ptr::null(),
                &raw mut hkey,
                &raw mut disp,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(Win32Error::from_win32(status));
        }
        Ok((RegistryKey { handle: hkey }, disp == REG_CREATED_NEW_KEY))
    }

    fn decode_reg_value(raw_type: REG_VALUE_TYPE, bytes: &[u8]) -> Result<RegValue, Win32Error> {
        match raw_type {
            REG_SZ => Ok(RegValue::Sz(decode_utf16_bytes_trimmed(bytes)?)),
            REG_EXPAND_SZ => Ok(RegValue::ExpandSz(decode_utf16_bytes_trimmed(bytes)?)),
            REG_MULTI_SZ => Ok(RegValue::MultiSz(decode_multi_sz_bytes(bytes)?)),
            REG_DWORD => {
                if bytes.len() < 4 {
                    return Err(Win32Error::InvalidArgument(
                        "REG_DWORD payload shorter than 4 bytes".into(),
                    ));
                }
                Ok(RegValue::Dword(u32::from_le_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3],
                ])))
            }
            REG_QWORD => {
                if bytes.len() < 8 {
                    return Err(Win32Error::InvalidArgument(
                        "REG_QWORD payload shorter than 8 bytes".into(),
                    ));
                }
                Ok(RegValue::Qword(u64::from_le_bytes([
                    bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
                ])))
            }
            REG_BINARY => Ok(RegValue::Binary(bytes.to_vec())),
            other => Ok(RegValue::Raw {
                raw_type: other,
                bytes: bytes.to_vec(),
            }),
        }
    }

    pub(super) fn query_value_handle(
        hkey: HKEY,
        name: Option<&str>,
    ) -> Result<Option<RegValue>, Win32Error> {
        let wide_name = name.map(to_wide_nul).transpose()?;
        let name_ptr = wide_name.as_ref().map_or(ptr::null(), Vec::as_ptr);

        let max_cap = u32::try_from(MAX_REG_VALUE_BYTES).unwrap_or(u32::MAX);
        let mut buf_size: u32 = 256;
        // Enough doublings to walk 256 -> 16 MiB step-by-step (the
        // HKEY_PERFORMANCE_DATA case, where the required size is
        // undefined and must be grown into), with headroom.
        for _ in 0..64 {
            let alloc_len = usize::try_from(buf_size).unwrap_or(MAX_REG_VALUE_BYTES);
            if alloc_len > MAX_REG_VALUE_BYTES {
                return Err(Win32Error::LimitExceeded(
                    "registry value exceeds 16 MiB".into(),
                ));
            }
            let mut buf = vec![0u8; alloc_len];
            let mut reg_type: REG_VALUE_TYPE = 0;
            let mut actual_size: u32 = buf_size;
            // SAFETY: `buf` has `actual_size` writable bytes; `name_ptr` is NUL-terminated or NULL.
            let status = unsafe {
                RegQueryValueExW(
                    hkey,
                    name_ptr,
                    ptr::null(),
                    &raw mut reg_type,
                    buf.as_mut_ptr(),
                    &raw mut actual_size,
                )
            };
            match status {
                ERROR_SUCCESS => {
                    let len = usize::try_from(actual_size).unwrap_or(0).min(buf.len());
                    buf.truncate(len);
                    return decode_reg_value(reg_type, &buf).map(Some);
                }
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA => {
                    // `actual_size` is COMPLETELY IGNORED here: on
                    // HKEY_PERFORMANCE_DATA Windows leaves it
                    // undefined (it may be 0, garbage, or stale), and
                    // trusting it would let a bogus huge value force
                    // an oversized allocation or a bogus small value
                    // spin forever. Growth is strictly doubling the
                    // buffer, clamped at the cap; reaching the cap
                    // without success is a limit error.
                    let doubled = buf_size.saturating_mul(2).min(max_cap);
                    if doubled <= buf_size {
                        return Err(Win32Error::LimitExceeded(
                            "registry value exceeds 16 MiB".into(),
                        ));
                    }
                    buf_size = doubled;
                }
                other => return Err(Win32Error::from_win32(other)),
            }
        }
        Err(Win32Error::LimitExceeded(
            "registry value size changed repeatedly during query".into(),
        ))
    }

    pub(super) fn set_value_handle(
        hkey: HKEY,
        name: Option<&str>,
        value: &RegValue,
    ) -> Result<(), Win32Error> {
        let wide_name = name.map(to_wide_nul).transpose()?;
        let name_ptr = wide_name.as_ref().map_or(ptr::null(), Vec::as_ptr);

        let (raw_type, bytes): (REG_VALUE_TYPE, Vec<u8>) = match value {
            RegValue::Sz(s) => {
                let wide = to_wide_nul(s)?;
                let mut out = Vec::with_capacity(wide.len() * 2);
                for u in wide {
                    out.extend_from_slice(&u.to_le_bytes());
                }
                (REG_SZ, out)
            }
            RegValue::ExpandSz(s) => {
                let wide = to_wide_nul(s)?;
                let mut out = Vec::with_capacity(wide.len() * 2);
                for u in wide {
                    out.extend_from_slice(&u.to_le_bytes());
                }
                (REG_EXPAND_SZ, out)
            }
            RegValue::MultiSz(items) => {
                // Empty elements cannot be represented (the empty
                // string is the REG_MULTI_SZ list terminator).
                super::validate_multi_sz_items(items)?;
                // Cumulative cap enforced BEFORE copying/encoding any
                // element: each item costs its UTF-16 units plus a NUL,
                // plus the final double-NUL terminator.
                let mut total: usize = 2;
                for item in items {
                    let units = item.encode_utf16().count();
                    let cost = units
                        .checked_add(1)
                        .and_then(|u| u.checked_mul(2))
                        .ok_or_else(|| {
                            Win32Error::LimitExceeded("registry value exceeds 16 MiB".into())
                        })?;
                    total = total.checked_add(cost).ok_or_else(|| {
                        Win32Error::LimitExceeded("registry value exceeds 16 MiB".into())
                    })?;
                    if total > MAX_REG_VALUE_BYTES {
                        return Err(Win32Error::LimitExceeded(
                            "registry value exceeds 16 MiB".into(),
                        ));
                    }
                }
                let mut out = Vec::with_capacity(total);
                for item in items {
                    for u in to_wide_nul(item)? {
                        out.extend_from_slice(&u.to_le_bytes());
                    }
                }
                out.extend_from_slice(&0u16.to_le_bytes());
                (REG_MULTI_SZ, out)
            }
            RegValue::Binary(b) => (REG_BINARY, b.clone()),
            RegValue::Dword(v) => (REG_DWORD, v.to_le_bytes().to_vec()),
            RegValue::Qword(v) => (REG_QWORD, v.to_le_bytes().to_vec()),
            RegValue::Raw { raw_type, bytes } => {
                if *raw_type == REG_MULTI_SZ {
                    super::validate_raw_multi_sz_bytes(bytes)?;
                }
                (*raw_type, bytes.clone())
            }
        };

        if bytes.len() > MAX_REG_VALUE_BYTES {
            return Err(Win32Error::LimitExceeded(
                "registry value exceeds 16 MiB".into(),
            ));
        }
        let cb_data = u32::try_from(bytes.len())
            .map_err(|_| Win32Error::LimitExceeded("registry value exceeds u32 length".into()))?;
        let data_ptr = if bytes.is_empty() {
            ptr::null()
        } else {
            bytes.as_ptr()
        };
        // SAFETY: `name_ptr` is NULL or NUL-terminated UTF-16; `data_ptr` is valid for `cb_data` bytes.
        let status = unsafe { RegSetValueExW(hkey, name_ptr, 0, raw_type, data_ptr, cb_data) };
        if status != ERROR_SUCCESS {
            return Err(Win32Error::from_win32(status));
        }
        Ok(())
    }

    pub(super) fn delete_value_handle(hkey: HKEY, name: Option<&str>) -> Result<bool, Win32Error> {
        let wide_name = name.map(to_wide_nul).transpose()?;
        let name_ptr = wide_name.as_ref().map_or(ptr::null(), Vec::as_ptr);
        // SAFETY: `name_ptr` is NULL or NUL-terminated UTF-16.
        let status = unsafe { RegDeleteValueW(hkey, name_ptr) };
        match status {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            other => Err(Win32Error::from_win32(other)),
        }
    }

    pub(super) fn delete_key(
        root: RootKey,
        subkey: &str,
        view: Wow64View,
    ) -> Result<bool, Win32Error> {
        let wide_sub = to_wide_nul(subkey)?;
        // SAFETY: `wide_sub` is NUL-terminated UTF-16.
        let status =
            unsafe { RegDeleteKeyExW(root.to_hkey(), wide_sub.as_ptr(), view.sam_flag(), 0) };
        match status {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            other => Err(Win32Error::from_win32(other)),
        }
    }

    pub(super) fn delete_tree(
        root: RootKey,
        subkey: &str,
        view: Wow64View,
    ) -> Result<bool, Win32Error> {
        // Open with `DELETE | KEY_READ | KEY_WRITE` so `RegDeleteTreeW` can
        // enumerate and delete all subkeys within the requested WOW64 view.
        let parent = match open_key(
            root,
            subkey,
            super::Rights::Raw(0x0001_0000 | 0x0002_0019 | 0x0002_0006),
            view,
        ) {
            Ok(k) => k,
            Err(Win32Error::NotFound) => return Ok(false),
            Err(err) => return Err(err),
        };
        // SAFETY: Deletes all subkeys/values under `parent.handle` first.
        let status = unsafe { RegDeleteTreeW(parent.handle, ptr::null()) };
        drop(parent);
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(Win32Error::from_win32(status));
        }
        delete_key(root, subkey, view)
    }

    pub(super) fn stat_handle(hkey: HKEY) -> Result<KeyStat, Win32Error> {
        let mut subkey_count = 0u32;
        let mut max_subkey_len = 0u32;
        let mut value_count = 0u32;
        let mut max_value_name_len = 0u32;
        let mut max_value_len = 0u32;
        let mut ft = FILETIME::default();
        // SAFETY: All output pointers are valid stack locals.
        let status = unsafe {
            RegQueryInfoKeyW(
                hkey,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
                &raw mut subkey_count,
                &raw mut max_subkey_len,
                ptr::null_mut(),
                &raw mut value_count,
                &raw mut max_value_name_len,
                &raw mut max_value_len,
                ptr::null_mut(),
                &raw mut ft,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(Win32Error::from_win32(status));
        }
        Ok(KeyStat {
            subkey_count,
            value_count,
            max_subkey_len,
            max_value_name_len,
            max_value_len,
            last_written_unix_ms: filetime_to_unix_ms(ft.dwLowDateTime, ft.dwHighDateTime),
        })
    }

    pub(super) fn enum_keys_handle(hkey: HKEY) -> Result<Vec<String>, Win32Error> {
        // Start from a small probe buffer and grow on `ERROR_MORE_DATA`
        // instead of paying a `RegQueryInfoKeyW` round trip per call.
        let mut name_buf = vec![0u16; 256];
        let mut out = Vec::new();
        let mut total_name_bytes: usize = 0;
        let mut index = 0u32;
        let mut exhausted = false;
        // Probe one extra index so exactly MAX_REG_ENUM_ENTRIES
        // entries succeed instead of being rejected at the boundary.
        while (index as usize) <= MAX_REG_ENUM_ENTRIES {
            let mut len = u32::try_from(name_buf.len()).unwrap_or(u32::MAX);
            // SAFETY: `name_buf` is valid for `len` `u16` units.
            let status = unsafe {
                RegEnumKeyExW(
                    hkey,
                    index,
                    name_buf.as_mut_ptr(),
                    &raw mut len,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            match status {
                ERROR_SUCCESS => {
                    let n = usize::try_from(len).unwrap_or(0).min(name_buf.len());
                    let name = String::from_utf16_lossy(&name_buf[..n]);
                    // Cumulative decoded-name byte cap (in addition
                    // to the entry-count cap), charged BEFORE the
                    // name is retained.
                    total_name_bytes =
                        total_name_bytes.checked_add(name.len()).ok_or_else(|| {
                            Win32Error::LimitExceeded(
                                "registry subkey enumeration name bytes exceed limit".into(),
                            )
                        })?;
                    if total_name_bytes > super::MAX_ENUM_NAME_BYTES {
                        return Err(Win32Error::LimitExceeded(
                            "registry subkey enumeration name bytes exceed limit".into(),
                        ));
                    }
                    out.push(name);
                    index += 1;
                }
                ERROR_NO_MORE_ITEMS => {
                    exhausted = true;
                    break;
                }
                ERROR_MORE_DATA => {
                    let next_cap = name_buf.len().saturating_mul(2).min(32_768);
                    if next_cap <= name_buf.len() {
                        return Err(Win32Error::LimitExceeded(
                            "registry subkey name too long".into(),
                        ));
                    }
                    name_buf.resize(next_cap, 0);
                }
                other => return Err(Win32Error::from_win32(other)),
            }
        }
        if !exhausted {
            return Err(Win32Error::LimitExceeded(format!(
                "registry subkey enumeration exceeds {MAX_REG_ENUM_ENTRIES} entries"
            )));
        }
        Ok(out)
    }

    pub(super) fn enum_values_handle(hkey: HKEY) -> Result<Vec<(String, RegValue)>, Win32Error> {
        // Probe buffers first; grow only on `ERROR_MORE_DATA`.
        let mut name_buf = vec![0u16; 256];
        let mut data_buf = vec![0u8; 256];
        let mut out = Vec::new();

        let mut index = 0u32;
        let mut exhausted = false;
        let mut total_bytes: usize = 0;
        // Probe one extra index so exactly MAX_REG_ENUM_ENTRIES
        // entries succeed instead of being rejected at the boundary.
        while (index as usize) <= MAX_REG_ENUM_ENTRIES {
            let mut name_len = u32::try_from(name_buf.len()).unwrap_or(u32::MAX);
            let mut data_len = u32::try_from(data_buf.len()).unwrap_or(u32::MAX);
            let mut raw_type: u32 = 0;
            // SAFETY: Both buffers are writable for their advertised capacities.
            let status = unsafe {
                RegEnumValueW(
                    hkey,
                    index,
                    name_buf.as_mut_ptr(),
                    &raw mut name_len,
                    ptr::null(),
                    &raw mut raw_type,
                    data_buf.as_mut_ptr(),
                    &raw mut data_len,
                )
            };
            match status {
                ERROR_SUCCESS => {
                    let n_chars = usize::try_from(name_len).unwrap_or(0).min(name_buf.len());
                    let n_bytes = usize::try_from(data_len).unwrap_or(0).min(data_buf.len());
                    let val_name = String::from_utf16_lossy(&name_buf[..n_chars]);
                    // Incremental aggregate pre-check BEFORE decoding
                    // this value: a worst-case decoded-size upper
                    // bound from the still-encoded bytes (incl.
                    // per-element MULTI_SZ descriptors) is charged
                    // against the remaining listing budget first, so
                    // an over-budget value is rejected without ever
                    // allocating its decoded form.
                    let upper =
                        crate::win32::decoded_len_upper_bound(raw_type, &data_buf[..n_bytes]);
                    let projected = total_bytes
                        .saturating_add(val_name.len())
                        .saturating_add(upper);
                    if projected > super::MAX_REG_LIST_TOTAL_BYTES {
                        return Err(Win32Error::LimitExceeded(format!(
                            "registry value listing exceeds {} total bytes",
                            super::MAX_REG_LIST_TOTAL_BYTES
                        )));
                    }
                    let val = decode_reg_value(raw_type, &data_buf[..n_bytes])?;
                    // Cumulative cap across ALL enumerated values,
                    // charged against the DECODED Rust representation
                    // (UTF-8 name length + decoded value length), not
                    // the raw registry byte size: UTF-8 expansion can
                    // exceed the raw UTF-16 size, so the raw charge
                    // would under-count retained memory. The charge
                    // is applied before this entry is retained.
                    total_bytes = total_bytes
                        .saturating_add(val_name.len())
                        .saturating_add(val.decoded_len());
                    if total_bytes > super::MAX_REG_LIST_TOTAL_BYTES {
                        return Err(Win32Error::LimitExceeded(format!(
                            "registry value listing exceeds {} total bytes",
                            super::MAX_REG_LIST_TOTAL_BYTES
                        )));
                    }
                    out.push((val_name, val));
                    index += 1;
                }
                ERROR_NO_MORE_ITEMS => {
                    exhausted = true;
                    break;
                }
                ERROR_MORE_DATA => {
                    let needed_bytes = usize::try_from(data_len).unwrap_or(data_buf.len());
                    if needed_bytes > MAX_REG_VALUE_BYTES {
                        return Err(Win32Error::LimitExceeded(
                            "registry value exceeds 16 MiB".into(),
                        ));
                    }
                    if needed_bytes > data_buf.len() {
                        data_buf.resize(needed_bytes, 0);
                    } else if name_buf.len() < 32_768 {
                        let next_name = name_buf.len().saturating_mul(2).min(32_768);
                        name_buf.resize(next_name, 0);
                    } else {
                        return Err(Win32Error::LimitExceeded(
                            "registry value name or data too large".into(),
                        ));
                    }
                }
                other => return Err(Win32Error::from_win32(other)),
            }
        }
        if !exhausted {
            return Err(Win32Error::LimitExceeded(format!(
                "registry value enumeration exceeds {MAX_REG_ENUM_ENTRIES} entries"
            )));
        }
        Ok(out)
    }
}
