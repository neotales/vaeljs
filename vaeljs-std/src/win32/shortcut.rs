//! Windows `.lnk` shell shortcut creation and inspection (`vael:win32/shortcut`).
//!
//! Uses COM `CoCreateInstance` (`CLSID_ShellLink` + `IShellLinkW` +
//! `IPersistFile`) with RAII `CoInitializeEx`/`CoUninitialize` (handling
//! `RPC_E_CHANGED_MODE`) and RAII COM interface pointer `Release` guards.

use std::path::{Path, PathBuf};

use super::Win32Error;

/// Window show state stored in a `.lnk` shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShortcutShowCmd {
    /// Normal window (`SW_SHOWNORMAL = 1`).
    #[default]
    Normal,
    /// Maximized window (`SW_SHOWMAXIMIZED = 3`).
    Maximized,
    /// Minimized window without stealing focus (`SW_SHOWMINNOACTIVE = 7`).
    Minimized,
    /// Minimized window with activation (`SW_SHOWMINIMIZED = 2`).
    /// Distinct from [`Self::Minimized`] so read-modify-write round
    /// trips are lossless.
    MinimizedActive,
}

impl ShortcutShowCmd {
    /// Converts to the Win32 `SW_*` integer value.
    #[must_use]
    pub const fn to_win32(self) -> i32 {
        match self {
            Self::Normal => 1,
            Self::Maximized => 3,
            Self::Minimized => 7,
            Self::MinimizedActive => 2,
        }
    }

    /// Maps a Win32 `SW_*` integer value to [`ShortcutShowCmd`].
    #[must_use]
    pub const fn from_win32(raw: i32) -> Self {
        match raw {
            3 => Self::Maximized,
            2 => Self::MinimizedActive,
            7 => Self::Minimized,
            _ => Self::Normal,
        }
    }
}

/// Options for creating or updating a `.lnk` shortcut via [`create`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateShortcutOptions {
    /// Output `.lnk` file path.
    pub lnk_path: PathBuf,
    /// Target executable, document, or folder path.
    pub target: String,
    /// Optional command-line arguments.
    pub arguments: Option<String>,
    /// Optional working directory.
    pub working_dir: Option<String>,
    /// Optional description / tooltip text.
    pub description: Option<String>,
    /// Optional icon resource file path.
    pub icon_location: Option<String>,
    /// Zero-based icon index inside `icon_location` (default `0`).
    pub icon_index: i32,
    /// Packed virtual-key / modifier hotkey word (`0` = none).
    pub hotkey: u16,
    /// Initial window show command (`Normal` by default).
    pub show_cmd: ShortcutShowCmd,
}

/// Parsed metadata read from an existing `.lnk` shortcut via [`read`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutInfo {
    /// Path of the `.lnk` file that was read.
    pub path: String,
    /// Target executable or file path (`IShellLinkW::GetPath` with `SLGP_RAWPATH`).
    pub target: String,
    /// Command-line arguments.
    pub arguments: String,
    /// Working directory.
    pub working_dir: String,
    /// Description / tooltip text.
    pub description: String,
    /// Icon resource path.
    pub icon_location: String,
    /// Icon index within `icon_location`.
    pub icon_index: i32,
    /// Packed hotkey word.
    pub hotkey: u16,
    /// Initial window show state.
    pub show_cmd: ShortcutShowCmd,
}

/// Returns `true` when running on Windows where Shell Link COM APIs are
/// available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

/// Validates a `.lnk` path for shortcut read/create operations.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if the path is not valid UTF-8, is
/// empty, contains NUL bytes, or does not end with `.lnk` (case-insensitively).
pub fn validate_lnk_path(path: &Path) -> Result<String, Win32Error> {
    let s = path.to_str().ok_or_else(|| {
        Win32Error::InvalidArgument("shortcut path must be valid UTF-8".to_owned())
    })?;
    if s.is_empty() || s.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "shortcut path must be non-empty without NUL bytes".to_owned(),
        ));
    }
    let has_lnk_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
    if !has_lnk_ext {
        return Err(Win32Error::InvalidArgument(
            "shortcut path must have a .lnk extension".to_owned(),
        ));
    }
    Ok(s.to_owned())
}

/// Validates [`CreateShortcutOptions`] before invoking COM Shell Link APIs.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if the `.lnk` path is invalid,
/// `target` is empty or contains NUL bytes, or any optional string contains NUL
/// bytes.
pub fn validate_create_options(opts: &CreateShortcutOptions) -> Result<String, Win32Error> {
    let lnk_str = validate_lnk_path(&opts.lnk_path)?;
    if opts.target.is_empty() || opts.target.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "shortcut target must be non-empty without NUL bytes".to_owned(),
        ));
    }
    for (label, val) in [
        ("arguments", opts.arguments.as_deref()),
        ("working_dir", opts.working_dir.as_deref()),
        ("description", opts.description.as_deref()),
        ("icon_location", opts.icon_location.as_deref()),
    ] {
        if let Some(s) = val
            && s.contains('\0')
        {
            return Err(Win32Error::InvalidArgument(format!(
                "shortcut {label} must not contain NUL bytes"
            )));
        }
    }
    Ok(lnk_str)
}

/// Creates or overwrites a Windows `.lnk` shortcut via `IShellLinkW` +
/// `IPersistFile`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/COM error.
pub fn create(opts: &CreateShortcutOptions) -> Result<(), Win32Error> {
    let lnk_str = validate_create_options(opts)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::create(&lnk_str, opts)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (lnk_str, opts);
        Err(Win32Error::UnsupportedPlatform)
    }
}

/// Reads metadata from an existing Windows `.lnk` shortcut via `IPersistFile`
/// + `IShellLinkW`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/COM error.
pub fn read(lnk_path: &Path) -> Result<ShortcutInfo, Win32Error> {
    let lnk_str = validate_lnk_path(lnk_path)?;
    #[cfg(target_os = "windows")]
    {
        win_impl::read(&lnk_str)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = lnk_str;
        Err(Win32Error::UnsupportedPlatform)
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use core::ffi::c_void;
    use std::ptr;

    use windows_sys::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, STGM_READ,
    };
    use windows_sys::Win32::UI::Shell::{SLGP_RAWPATH, ShellLink};
    use windows_sys::core::{BOOL, GUID, HRESULT, IUnknown_Vtbl, PCWSTR, PWSTR};

    use super::{CreateShortcutOptions, ShortcutInfo, ShortcutShowCmd};
    use crate::win32::{Win32Error, to_wide_nul};

    const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);
    const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);

    #[repr(C)]
    struct IShellLinkWVtbl {
        base: IUnknown_Vtbl,
        get_path: unsafe extern "system" fn(
            this: *mut c_void,
            psz_file: PWSTR,
            cch: i32,
            pfd: *mut c_void,
            f_flags: u32,
        ) -> HRESULT,
        get_id_list:
            unsafe extern "system" fn(this: *mut c_void, ppidl: *mut *mut c_void) -> HRESULT,
        set_id_list: unsafe extern "system" fn(this: *mut c_void, pidl: *const c_void) -> HRESULT,
        get_description:
            unsafe extern "system" fn(this: *mut c_void, psz_name: PWSTR, cch: i32) -> HRESULT,
        set_description: unsafe extern "system" fn(this: *mut c_void, psz_name: PCWSTR) -> HRESULT,
        get_working_directory:
            unsafe extern "system" fn(this: *mut c_void, psz_dir: PWSTR, cch: i32) -> HRESULT,
        set_working_directory:
            unsafe extern "system" fn(this: *mut c_void, psz_dir: PCWSTR) -> HRESULT,
        get_arguments:
            unsafe extern "system" fn(this: *mut c_void, psz_args: PWSTR, cch: i32) -> HRESULT,
        set_arguments: unsafe extern "system" fn(this: *mut c_void, psz_args: PCWSTR) -> HRESULT,
        get_hotkey: unsafe extern "system" fn(this: *mut c_void, pw_hotkey: *mut u16) -> HRESULT,
        set_hotkey: unsafe extern "system" fn(this: *mut c_void, w_hotkey: u16) -> HRESULT,
        get_show_cmd:
            unsafe extern "system" fn(this: *mut c_void, pi_show_cmd: *mut i32) -> HRESULT,
        set_show_cmd: unsafe extern "system" fn(this: *mut c_void, i_show_cmd: i32) -> HRESULT,
        get_icon_location: unsafe extern "system" fn(
            this: *mut c_void,
            psz_icon_path: PWSTR,
            cch: i32,
            pi_icon: *mut i32,
        ) -> HRESULT,
        set_icon_location: unsafe extern "system" fn(
            this: *mut c_void,
            psz_icon_path: PCWSTR,
            i_icon: i32,
        ) -> HRESULT,
        set_relative_path: unsafe extern "system" fn(
            this: *mut c_void,
            psz_path_rel: PCWSTR,
            dw_reserved: u32,
        ) -> HRESULT,
        resolve: unsafe extern "system" fn(this: *mut c_void, hwnd: HWND, f_flags: u32) -> HRESULT,
        set_path: unsafe extern "system" fn(this: *mut c_void, psz_file: PCWSTR) -> HRESULT,
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        base: IUnknown_Vtbl,
        get_class_id:
            unsafe extern "system" fn(this: *mut c_void, p_class_id: *mut GUID) -> HRESULT,
        is_dirty: unsafe extern "system" fn(this: *mut c_void) -> HRESULT,
        load: unsafe extern "system" fn(
            this: *mut c_void,
            psz_file_name: PCWSTR,
            dw_mode: u32,
        ) -> HRESULT,
        save: unsafe extern "system" fn(
            this: *mut c_void,
            psz_file_name: PCWSTR,
            f_remember: BOOL,
        ) -> HRESULT,
        save_completed:
            unsafe extern "system" fn(this: *mut c_void, psz_file_name: PCWSTR) -> HRESULT,
        get_cur_file:
            unsafe extern "system" fn(this: *mut c_void, ppsz_file_name: *mut PWSTR) -> HRESULT,
    }

    struct ComInitGuard {
        should_uninit: bool,
    }

    impl ComInitGuard {
        fn init() -> Result<Self, Win32Error> {
            // SAFETY: Standard apartment-threaded COM initialization for ShellLink.
            let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
            if hr == S_OK || hr == S_FALSE {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(Win32Error::from_hresult(hr))
            }
        }
    }

    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Matches successful `CoInitializeEx` on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComPtr(*mut c_void);

    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: Every COM interface starts with `IUnknown_Vtbl` at offset 0.
                unsafe {
                    let vtbl = *(self.0.cast::<*const IUnknown_Vtbl>());
                    ((*vtbl).Release)(self.0);
                }
            }
        }
    }

    fn check_hr(hr: HRESULT) -> Result<(), Win32Error> {
        if hr < 0 {
            Err(Win32Error::from_hresult(hr))
        } else {
            Ok(())
        }
    }

    fn create_shell_link() -> Result<(ComPtr, ComPtr), Win32Error> {
        let mut sl_raw: *mut c_void = ptr::null_mut();
        let clsid = ShellLink;
        let iid_sl = IID_ISHELL_LINK_W;
        // SAFETY: `clsid` and `iid_sl` are stack-bound GUID values.
        let hr = unsafe {
            CoCreateInstance(
                &raw const clsid,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &raw const iid_sl,
                &raw mut sl_raw,
            )
        };
        check_hr(hr)?;
        let sl = ComPtr(sl_raw);
        let mut pf_raw: *mut c_void = ptr::null_mut();
        let iid_pf = IID_IPERSIST_FILE;
        // SAFETY: `sl.0` is a valid `IShellLinkW` COM pointer and `iid_pf` is a stack-bound GUID.
        let qi_hr = unsafe {
            let vtbl = *(sl.0.cast::<*const IShellLinkWVtbl>());
            ((*vtbl).base.QueryInterface)(sl.0, &raw const iid_pf, &raw mut pf_raw)
        };
        check_hr(qi_hr)?;
        Ok((sl, ComPtr(pf_raw)))
    }

    pub(super) fn create(lnk_str: &str, opts: &CreateShortcutOptions) -> Result<(), Win32Error> {
        let _com = ComInitGuard::init()?;
        let (sl, pf) = create_shell_link()?;

        let wide_lnk = to_wide_nul(lnk_str)?;
        let wide_target = to_wide_nul(&opts.target)?;
        let wide_args = opts.arguments.as_deref().map(to_wide_nul).transpose()?;
        let wide_wd = opts.working_dir.as_deref().map(to_wide_nul).transpose()?;
        let wide_desc = opts.description.as_deref().map(to_wide_nul).transpose()?;
        let wide_icon = opts.icon_location.as_deref().map(to_wide_nul).transpose()?;

        // SAFETY: `sl.0` and `pf.0` are valid `IShellLinkW` / `IPersistFile` pointers and all UTF-16 slices are NUL-terminated.
        unsafe {
            let vtbl = *(sl.0.cast::<*const IShellLinkWVtbl>());
            check_hr(((*vtbl).set_path)(sl.0, wide_target.as_ptr()))?;
            if let Some(ref w) = wide_args {
                check_hr(((*vtbl).set_arguments)(sl.0, w.as_ptr()))?;
            }
            if let Some(ref w) = wide_wd {
                check_hr(((*vtbl).set_working_directory)(sl.0, w.as_ptr()))?;
            }
            if let Some(ref w) = wide_desc {
                check_hr(((*vtbl).set_description)(sl.0, w.as_ptr()))?;
            }
            if let Some(ref w) = wide_icon {
                check_hr(((*vtbl).set_icon_location)(
                    sl.0,
                    w.as_ptr(),
                    opts.icon_index,
                ))?;
            }
            if opts.hotkey != 0 {
                check_hr(((*vtbl).set_hotkey)(sl.0, opts.hotkey))?;
            }
            check_hr(((*vtbl).set_show_cmd)(sl.0, opts.show_cmd.to_win32()))?;

            let pf_vtbl = *(pf.0.cast::<*const IPersistFileVtbl>());
            check_hr(((*pf_vtbl).save)(pf.0, wide_lnk.as_ptr(), 1))?;
        }
        Ok(())
    }

    fn read_wide_field(buf: &[u16]) -> String {
        let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    pub(super) fn read(lnk_str: &str) -> Result<ShortcutInfo, Win32Error> {
        let _com = ComInitGuard::init()?;
        let (sl, pf) = create_shell_link()?;
        let wide_lnk = to_wide_nul(lnk_str)?;

        let mut icon_index: i32 = 0;
        let mut hotkey: u16 = 0;
        let mut show_cmd: i32 = 1;

        // SAFETY: `pf.0` and `sl.0` are valid COM pointers.
        let vtbl = unsafe {
            let pf_vtbl = *(pf.0.cast::<*const IPersistFileVtbl>());
            check_hr(((*pf_vtbl).load)(pf.0, wide_lnk.as_ptr(), STGM_READ))?;
            *(sl.0.cast::<*const IShellLinkWVtbl>())
        };

        // Grow-on-demand: start small (512 units) and retry larger only
        // when the previous buffer came back full. Win32 APIs write a
        // NUL terminator even when truncating, so a NUL in the LAST
        // slot (`buf.len() - 1` filled) is indistinguishable from
        // truncation and must grow too; at the maximum buffer that
        // case is `LimitExceeded`, never a silently truncated string.
        fn read_growing<F>(mut get: F) -> Result<String, Win32Error>
        where
            F: FnMut(&mut [u16]) -> Result<(), Win32Error>,
        {
            const MAX_CAP: usize = 32_768;
            for cap in [512usize, 2048, 8192, MAX_CAP] {
                let mut buf = vec![0u16; cap];
                get(&mut buf)?;
                match buf.iter().position(|&u| u == 0) {
                    Some(pos) if pos + 1 < cap => {
                        return Ok(read_wide_field(&buf));
                    }
                    _ if cap == MAX_CAP => {
                        return Err(Win32Error::LimitExceeded(
                            "shortcut field exceeds maximum length".to_owned(),
                        ));
                    }
                    _ => continue,
                }
            }
            Err(Win32Error::LimitExceeded(
                "shortcut field exceeds maximum length".to_owned(),
            ))
        }

        let target = read_growing(|buf| {
            // SAFETY: `buf` is writable for `buf.len()` units.
            unsafe {
                check_hr(((*vtbl).get_path)(
                    sl.0,
                    buf.as_mut_ptr(),
                    i32::try_from(buf.len()).unwrap_or(32_768),
                    ptr::null_mut(),
                    SLGP_RAWPATH as u32,
                ))
            }
        })?;
        // `IShellLinkW::GetPath` never returns more than `MAX_PATH`
        // (260 UTF-16 units including the NUL) regardless of buffer
        // size, so a returned length of 259 may be a silently
        // truncated prefix of a longer target path — and a NUL in
        // the last slot (`buf.len() - 1`) of any smaller buffer has
        // the same ambiguity (already grown past by `read_growing`,
        // except at the ceiling above). Treat 259+ as potentially
        // truncated and fail closed instead of reporting a wrong
        // target. A legitimate exactly-259-unit target is rejected
        // conservatively: it is indistinguishable from truncation.
        if target.encode_utf16().count() >= 259 {
            return Err(Win32Error::LimitExceeded(
                "shortcut target path meets or exceeds MAX_PATH limit; \
                 GetPath result may be truncated"
                    .to_owned(),
            ));
        }
        let arguments = read_growing(|buf| unsafe {
            check_hr(((*vtbl).get_arguments)(
                sl.0,
                buf.as_mut_ptr(),
                i32::try_from(buf.len()).unwrap_or(32_768),
            ))
        })?;
        let working_dir = read_growing(|buf| unsafe {
            check_hr(((*vtbl).get_working_directory)(
                sl.0,
                buf.as_mut_ptr(),
                i32::try_from(buf.len()).unwrap_or(32_768),
            ))
        })?;
        let description = read_growing(|buf| unsafe {
            check_hr(((*vtbl).get_description)(
                sl.0,
                buf.as_mut_ptr(),
                i32::try_from(buf.len()).unwrap_or(4096),
            ))
        })?;
        let icon_location = read_growing(|buf| unsafe {
            check_hr(((*vtbl).get_icon_location)(
                sl.0,
                buf.as_mut_ptr(),
                i32::try_from(buf.len()).unwrap_or(32_768),
                &raw mut icon_index,
            ))
        })?;
        // SAFETY: `sl.0` is a valid COM pointer; scalar outputs by pointer.
        unsafe {
            check_hr(((*vtbl).get_hotkey)(sl.0, &raw mut hotkey))?;
            check_hr(((*vtbl).get_show_cmd)(sl.0, &raw mut show_cmd))?;
        }

        Ok(ShortcutInfo {
            path: lnk_str.to_owned(),
            target,
            arguments,
            working_dir,
            description,
            icon_location,
            icon_index,
            hotkey,
            show_cmd: ShortcutShowCmd::from_win32(show_cmd),
        })
    }
}
