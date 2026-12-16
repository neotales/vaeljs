//! Standard user directories, XDG Base Directory Specification, and `.NET SpecialFolder`
//! resolution (`vael:os/dirs`).
//!
//! All directory resolvers have both real-host entrypoints (such as [`home_dir`]
//! and [`special_folder`]) and pure, deterministic `*_with(&DirEnv)` functions
//! that operate against an explicit [`DirEnv`] abstraction without mutating
//! process environment variables.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

/// Target platform semantics used by [`DirEnv`] when resolving directories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirPlatform {
    /// Linux and other POSIX/XDG-compliant Unix systems.
    Linux,
    /// macOS (`darwin`).
    MacOs,
    /// Microsoft Windows.
    Windows,
}

impl DirPlatform {
    /// Returns the [`DirPlatform`] corresponding to the compilation target.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone)]
enum EnvSource {
    Host,
    Mock(BTreeMap<String, String>),
}

/// Environment and platform abstraction for pure, unit-testable directory resolution.
#[derive(Debug, Clone)]
pub struct DirEnv {
    platform: DirPlatform,
    source: EnvSource,
    user_dirs_config: Option<String>,
    temp_override: Option<PathBuf>,
}

impl DirEnv {
    /// Creates a [`DirEnv`] backed by the live host environment and target platform.
    #[must_use]
    pub const fn host() -> Self {
        Self {
            platform: DirPlatform::current(),
            source: EnvSource::Host,
            user_dirs_config: None,
            temp_override: None,
        }
    }

    /// Creates an empty, isolated [`DirEnv`] for the specified `platform`.
    #[must_use]
    pub const fn mock(platform: DirPlatform) -> Self {
        Self {
            platform,
            source: EnvSource::Mock(BTreeMap::new()),
            user_dirs_config: None,
            temp_override: None,
        }
    }

    /// Inserts or replaces an environment variable in a mock [`DirEnv`].
    ///
    /// Has no effect if `self` was created with [`DirEnv::host`].
    #[must_use]
    pub fn with_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        if let EnvSource::Mock(ref mut map) = self.source {
            map.insert(key.into(), value.into());
        }
        self
    }

    /// Supplies `user-dirs.dirs` configuration content for a mock [`DirEnv`].
    #[must_use]
    pub fn with_user_dirs_config(mut self, content: impl Into<String>) -> Self {
        self.user_dirs_config = Some(content.into());
        self
    }

    /// Overrides the fallback temporary directory for a mock [`DirEnv`].
    #[must_use]
    pub fn with_temp_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.temp_override = Some(path.into());
        self
    }

    /// Returns the target platform configured for this environment.
    #[must_use]
    pub const fn platform(&self) -> DirPlatform {
        self.platform
    }

    fn is_host(&self) -> bool {
        matches!(self.source, EnvSource::Host)
    }

    /// Reads an environment variable from the live host or mock environment.
    ///
    /// Windows lookups are case-insensitive, matching the platform. Host
    /// lookups return `None` for names whose value is not valid UTF-8.
    #[must_use]
    pub fn var(&self, name: &str) -> Option<String> {
        self.lookup_var(name)
    }

    fn lookup_var(&self, name: &str) -> Option<String> {
        match &self.source {
            EnvSource::Host => std::env::var(name).ok(),
            EnvSource::Mock(map) => {
                if let Some(val) = map.get(name) {
                    return Some(val.clone());
                }
                if self.platform == DirPlatform::Windows {
                    return map
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| v.clone());
                }
                None
            }
        }
    }

    fn abs_var(&self, name: &str) -> Option<PathBuf> {
        let raw = self.lookup_var(name)?;
        if is_valid_abs_path(self.platform, &raw) {
            Some(PathBuf::from(raw))
        } else {
            None
        }
    }

    fn read_user_dirs_config(&self) -> Option<String> {
        if let Some(ref content) = self.user_dirs_config {
            return Some(content.clone());
        }
        if !self.is_host() || self.platform != DirPlatform::Linux {
            return None;
        }
        let cfg = config_dir_with(self)?;
        crate::os::release::read_bounded_utf8(&cfg.join("user-dirs.dirs")).ok()
    }
}

/// Directories defined by the XDG Base Directory Specification.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct XdgDirs {
    /// `$XDG_CONFIG_HOME` or `$HOME/.config`.
    pub config_home: Option<PathBuf>,
    /// `$XDG_DATA_HOME` or `$HOME/.local/share`.
    pub data_home: Option<PathBuf>,
    /// `$XDG_CACHE_HOME` or `$HOME/.cache`.
    pub cache_home: Option<PathBuf>,
    /// `$XDG_STATE_HOME` or `$HOME/.local/state`.
    pub state_home: Option<PathBuf>,
    /// `$XDG_RUNTIME_DIR` when set to a valid absolute path; otherwise `None`.
    pub runtime_dir: Option<PathBuf>,
    /// Ordered preference list from `$XDG_DATA_DIRS` (default `["/usr/local/share", "/usr/share"]`).
    pub data_dirs: Vec<PathBuf>,
    /// Ordered preference list from `$XDG_CONFIG_DIRS` (default `["/etc/xdg"]`).
    pub config_dirs: Vec<PathBuf>,
}

/// `.NET System.Environment.SpecialFolder` directory identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpecialFolder {
    /// The user's profile/home directory (`~` / `%USERPROFILE%`).
    UserProfile,
    /// Roaming per-user application configuration/data directory.
    ApplicationData,
    /// Local (non-roaming) per-user application data directory.
    LocalApplicationData,
    /// Machine-wide shared application data directory (`/usr/share` / `%ProgramData%`).
    CommonApplicationData,
    /// The user's Desktop directory.
    Desktop,
    /// The user's Documents directory.
    MyDocuments,
    /// Alias for [`SpecialFolder::MyDocuments`].
    Personal,
    /// The user's Downloads directory.
    Downloads,
    /// The user's Pictures directory.
    MyPictures,
    /// The user's Music directory.
    MyMusic,
    /// The user's Videos / Movies directory.
    MyVideos,
    /// The user's document Templates directory.
    Templates,
    /// Installed fonts directory.
    Fonts,
    /// System Program Files / Applications directory.
    ProgramFiles,
    /// 32-bit Program Files directory on 64-bit Windows (`ProgramFiles(x86)`).
    ProgramFilesX86,
    /// Windows `System32` directory.
    System,
    /// Windows root directory (`C:\Windows`).
    Windows,
    /// Temporary files directory.
    Temp,
}

impl SpecialFolder {
    /// Parses a `.NET SpecialFolder` name into [`SpecialFolder`].
    ///
    /// Matches canonical `PascalCase` names (such as `"ApplicationData"` or
    /// `"ProgramFilesX86"`) as well as case-insensitive, camelCase, kebab-case,
    /// and `snake_case` equivalents.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let normalized: String = name
            .trim()
            .chars()
            .filter(|&c| c != '-' && c != '_')
            .map(|c| c.to_ascii_lowercase())
            .collect();

        match normalized.as_str() {
            "userprofile" => Some(Self::UserProfile),
            "applicationdata" => Some(Self::ApplicationData),
            "localapplicationdata" => Some(Self::LocalApplicationData),
            "commonapplicationdata" => Some(Self::CommonApplicationData),
            "desktop" => Some(Self::Desktop),
            "mydocuments" => Some(Self::MyDocuments),
            "personal" => Some(Self::Personal),
            "downloads" => Some(Self::Downloads),
            "mypictures" => Some(Self::MyPictures),
            "mymusic" => Some(Self::MyMusic),
            "myvideos" => Some(Self::MyVideos),
            "templates" => Some(Self::Templates),
            "fonts" => Some(Self::Fonts),
            "programfiles" => Some(Self::ProgramFiles),
            "programfilesx86" => Some(Self::ProgramFilesX86),
            "system" => Some(Self::System),
            "windows" => Some(Self::Windows),
            "temp" => Some(Self::Temp),
            _ => None,
        }
    }

    /// Returns the canonical `.NET SpecialFolder` `PascalCase` name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserProfile => "UserProfile",
            Self::ApplicationData => "ApplicationData",
            Self::LocalApplicationData => "LocalApplicationData",
            Self::CommonApplicationData => "CommonApplicationData",
            Self::Desktop => "Desktop",
            Self::MyDocuments => "MyDocuments",
            Self::Personal => "Personal",
            Self::Downloads => "Downloads",
            Self::MyPictures => "MyPictures",
            Self::MyMusic => "MyMusic",
            Self::MyVideos => "MyVideos",
            Self::Templates => "Templates",
            Self::Fonts => "Fonts",
            Self::ProgramFiles => "ProgramFiles",
            Self::ProgramFilesX86 => "ProgramFilesX86",
            Self::System => "System",
            Self::Windows => "Windows",
            Self::Temp => "Temp",
        }
    }
}

impl fmt::Display for SpecialFolder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Returns the user's home directory on the current host.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    home_dir_with(&DirEnv::host())
}

/// Resolves the user's home directory using `env`.
#[must_use]
pub fn home_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux | DirPlatform::MacOs => env.abs_var("HOME"),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Profile)
            {
                return Some(path);
            }
            if let Some(profile) = env.abs_var("USERPROFILE") {
                return Some(profile);
            }
            if let (Some(drive), Some(path)) =
                (env.lookup_var("HOMEDRIVE"), env.lookup_var("HOMEPATH"))
            {
                let combined = format!("{drive}{path}");
                if is_valid_abs_path(DirPlatform::Windows, &combined) {
                    return Some(PathBuf::from(combined));
                }
            }
            None
        }
    }
}

/// Returns the user's configuration directory on the current host.
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    config_dir_with(&DirEnv::host())
}

/// Resolves the user's configuration directory using `env`.
#[must_use]
pub fn config_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => env
            .abs_var("XDG_CONFIG_HOME")
            .or_else(|| home_joined(env, &[".config"])),
        DirPlatform::MacOs => home_joined(env, &["Library", "Application Support"]),
        DirPlatform::Windows => windows_roaming_app_data(env),
    }
}

/// Returns the user's data directory on the current host.
#[must_use]
pub fn data_dir() -> Option<PathBuf> {
    data_dir_with(&DirEnv::host())
}

/// Resolves the user's data directory using `env`.
#[must_use]
pub fn data_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => env
            .abs_var("XDG_DATA_HOME")
            .or_else(|| home_joined(env, &[".local", "share"])),
        DirPlatform::MacOs => home_joined(env, &["Library", "Application Support"]),
        DirPlatform::Windows => windows_roaming_app_data(env),
    }
}

/// Returns the user's local (non-roaming) data directory on the current host.
#[must_use]
pub fn local_data_dir() -> Option<PathBuf> {
    local_data_dir_with(&DirEnv::host())
}

/// Resolves the user's local (non-roaming) data directory using `env`.
#[must_use]
pub fn local_data_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => env
            .abs_var("XDG_DATA_HOME")
            .or_else(|| home_joined(env, &[".local", "share"])),
        DirPlatform::MacOs => home_joined(env, &["Library", "Application Support"]),
        DirPlatform::Windows => windows_local_app_data(env),
    }
}

/// Returns the user's cache directory on the current host.
#[must_use]
pub fn cache_dir() -> Option<PathBuf> {
    cache_dir_with(&DirEnv::host())
}

/// Resolves the user's cache directory using `env`.
#[must_use]
pub fn cache_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => env
            .abs_var("XDG_CACHE_HOME")
            .or_else(|| home_joined(env, &[".cache"])),
        DirPlatform::MacOs => home_joined(env, &["Library", "Caches"]),
        DirPlatform::Windows => windows_local_app_data(env),
    }
}

/// Returns the user's state directory on the current host.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    state_dir_with(&DirEnv::host())
}

/// Resolves the user's state directory using `env`.
///
/// Returns `Some($XDG_STATE_HOME)` (or `$HOME/.local/state`) on Linux, and
/// `None` on macOS and Windows.
#[must_use]
pub fn state_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => env
            .abs_var("XDG_STATE_HOME")
            .or_else(|| home_joined(env, &[".local", "state"])),
        DirPlatform::MacOs | DirPlatform::Windows => None,
    }
}

/// Returns the user's XDG runtime directory on the current host.
#[must_use]
pub fn runtime_dir() -> Option<PathBuf> {
    runtime_dir_with(&DirEnv::host())
}

/// Resolves `$XDG_RUNTIME_DIR` using `env`.
///
/// Per the XDG Base Directory Specification, returns `None` when unset,
/// relative, or on non-Linux platforms.
#[must_use]
pub fn runtime_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => env.abs_var("XDG_RUNTIME_DIR"),
        DirPlatform::MacOs | DirPlatform::Windows => None,
    }
}

/// Returns the temporary files directory on the current host.
#[must_use]
pub fn temp_dir() -> PathBuf {
    temp_dir_with(&DirEnv::host())
}

/// Resolves the temporary files directory using `env`.
#[must_use]
pub fn temp_dir_with(env: &DirEnv) -> PathBuf {
    if let Some(ref override_path) = env.temp_override {
        return override_path.clone();
    }
    if env.is_host() {
        return std::env::temp_dir();
    }
    match env.platform {
        DirPlatform::Linux | DirPlatform::MacOs => env
            .abs_var("TMPDIR")
            .unwrap_or_else(|| PathBuf::from("/tmp")),
        DirPlatform::Windows => env
            .abs_var("TMP")
            .or_else(|| env.abs_var("TEMP"))
            .or_else(|| home_joined(env, &["AppData", "Local", "Temp"]))
            .or_else(|| {
                windows_root(env).map(|w| join_platform_path(DirPlatform::Windows, &w, &["Temp"]))
            })
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\Temp")),
    }
}

/// Returns the user's Desktop directory on the current host.
#[must_use]
pub fn desktop_dir() -> Option<PathBuf> {
    desktop_dir_with(&DirEnv::host())
}

/// Resolves the user's Desktop directory using `env`.
#[must_use]
pub fn desktop_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_DESKTOP_DIR", "Desktop"),
        DirPlatform::MacOs => home_joined(env, &["Desktop"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Desktop)
            {
                return Some(path);
            }
            home_joined(env, &["Desktop"])
        }
    }
}

/// Returns the user's Documents directory on the current host.
#[must_use]
pub fn documents_dir() -> Option<PathBuf> {
    documents_dir_with(&DirEnv::host())
}

/// Resolves the user's Documents directory using `env`.
#[must_use]
pub fn documents_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_DOCUMENTS_DIR", "Documents"),
        DirPlatform::MacOs => home_joined(env, &["Documents"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Documents)
            {
                return Some(path);
            }
            home_joined(env, &["Documents"])
        }
    }
}

/// Returns the user's Downloads directory on the current host.
#[must_use]
pub fn downloads_dir() -> Option<PathBuf> {
    downloads_dir_with(&DirEnv::host())
}

/// Resolves the user's Downloads directory using `env`.
#[must_use]
pub fn downloads_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_DOWNLOAD_DIR", "Downloads"),
        DirPlatform::MacOs => home_joined(env, &["Downloads"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Downloads)
            {
                return Some(path);
            }
            home_joined(env, &["Downloads"])
        }
    }
}

/// Returns the user's Pictures directory on the current host.
#[must_use]
pub fn pictures_dir() -> Option<PathBuf> {
    pictures_dir_with(&DirEnv::host())
}

/// Resolves the user's Pictures directory using `env`.
#[must_use]
pub fn pictures_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_PICTURES_DIR", "Pictures"),
        DirPlatform::MacOs => home_joined(env, &["Pictures"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Pictures)
            {
                return Some(path);
            }
            home_joined(env, &["Pictures"])
        }
    }
}

/// Returns the full set of XDG Base Directory paths on the current host.
#[must_use]
pub fn xdg_dirs() -> XdgDirs {
    xdg_dirs_with(&DirEnv::host())
}

/// Resolves the XDG Base Directory paths using `env`.
///
/// Strictly follows the XDG Base Directory Specification on Linux/Unix:
/// relative paths in `XDG_*` variables are ignored and fall back to spec
/// defaults (`$HOME/.config`, `$HOME/.local/share`, `$HOME/.cache`,
/// `$HOME/.local/state`, `XDG_DATA_DIRS = ["/usr/local/share", "/usr/share"]`,
/// `XDG_CONFIG_DIRS = ["/etc/xdg"]`, and `XDG_RUNTIME_DIR = None`).
#[must_use]
pub fn xdg_dirs_with(env: &DirEnv) -> XdgDirs {
    if env.platform == DirPlatform::Windows {
        return XdgDirs {
            config_home: env
                .abs_var("XDG_CONFIG_HOME")
                .or_else(|| config_dir_with(env)),
            data_home: env.abs_var("XDG_DATA_HOME").or_else(|| data_dir_with(env)),
            cache_home: env
                .abs_var("XDG_CACHE_HOME")
                .or_else(|| cache_dir_with(env)),
            state_home: env.abs_var("XDG_STATE_HOME"),
            runtime_dir: env.abs_var("XDG_RUNTIME_DIR"),
            data_dirs: Vec::new(),
            config_dirs: Vec::new(),
        };
    }

    let config_home = env
        .abs_var("XDG_CONFIG_HOME")
        .or_else(|| home_joined(env, &[".config"]));
    let data_home = env
        .abs_var("XDG_DATA_HOME")
        .or_else(|| home_joined(env, &[".local", "share"]));
    let cache_home = env
        .abs_var("XDG_CACHE_HOME")
        .or_else(|| home_joined(env, &[".cache"]));
    let state_home = env
        .abs_var("XDG_STATE_HOME")
        .or_else(|| home_joined(env, &[".local", "state"]));
    let runtime_dir = env.abs_var("XDG_RUNTIME_DIR");

    let data_dirs = parse_xdg_path_list(
        env.platform,
        env.lookup_var("XDG_DATA_DIRS").as_deref(),
        &["/usr/local/share", "/usr/share"],
    );
    let config_dirs = parse_xdg_path_list(
        env.platform,
        env.lookup_var("XDG_CONFIG_DIRS").as_deref(),
        &["/etc/xdg"],
    );

    XdgDirs {
        config_home,
        data_home,
        cache_home,
        state_home,
        runtime_dir,
        data_dirs,
        config_dirs,
    }
}

/// Resolves a `.NET SpecialFolder` on the current host.
#[must_use]
pub fn special_folder(folder: SpecialFolder) -> Option<PathBuf> {
    special_folder_with(folder, &DirEnv::host())
}

/// Resolves a `.NET SpecialFolder` using `env`.
#[must_use]
pub fn special_folder_with(folder: SpecialFolder, env: &DirEnv) -> Option<PathBuf> {
    match folder {
        SpecialFolder::UserProfile => home_dir_with(env),
        SpecialFolder::ApplicationData => config_dir_with(env),
        SpecialFolder::LocalApplicationData => local_data_dir_with(env),
        SpecialFolder::CommonApplicationData => common_application_data(env),
        SpecialFolder::Desktop => desktop_dir_with(env),
        SpecialFolder::MyDocuments | SpecialFolder::Personal => documents_dir_with(env),
        SpecialFolder::Downloads => downloads_dir_with(env),
        SpecialFolder::MyPictures => pictures_dir_with(env),
        SpecialFolder::MyMusic => music_dir_with(env),
        SpecialFolder::MyVideos => videos_dir_with(env),
        SpecialFolder::Templates => templates_dir_with(env),
        SpecialFolder::Fonts => fonts_dir_with(env),
        SpecialFolder::ProgramFiles => program_files_dir_with(env),
        SpecialFolder::ProgramFilesX86 => program_files_x86_dir_with(env),
        SpecialFolder::System => system_dir_with(env),
        SpecialFolder::Windows => windows_dir_with(env),
        SpecialFolder::Temp => Some(temp_dir_with(env)),
    }
}

fn common_application_data(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => Some(PathBuf::from("/usr/share")),
        DirPlatform::MacOs => Some(PathBuf::from("/Library/Application Support")),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::ProgramData)
            {
                return Some(path);
            }
            env.abs_var("ProgramData")
                .or_else(|| env.abs_var("ALLUSERSPROFILE"))
        }
    }
}

fn music_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_MUSIC_DIR", "Music"),
        DirPlatform::MacOs => home_joined(env, &["Music"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Music)
            {
                return Some(path);
            }
            home_joined(env, &["Music"])
        }
    }
}

fn videos_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_VIDEOS_DIR", "Videos"),
        DirPlatform::MacOs => home_joined(env, &["Movies"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Videos)
            {
                return Some(path);
            }
            home_joined(env, &["Videos"])
        }
    }
}

fn templates_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => xdg_user_dir(env, "XDG_TEMPLATES_DIR", "Templates"),
        DirPlatform::MacOs => None,
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Templates)
            {
                return Some(path);
            }
            windows_roaming_app_data(env).map(|base| {
                join_platform_path(
                    DirPlatform::Windows,
                    &base,
                    &["Microsoft", "Windows", "Templates"],
                )
            })
        }
    }
}

fn fonts_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => {
            data_dir_with(env).map(|d| join_platform_path(DirPlatform::Linux, &d, &["fonts"]))
        }
        DirPlatform::MacOs => home_joined(env, &["Library", "Fonts"]),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Fonts)
            {
                return Some(path);
            }
            windows_root(env).map(|w| join_platform_path(DirPlatform::Windows, &w, &["Fonts"]))
        }
    }
}

fn program_files_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux => None,
        DirPlatform::MacOs => Some(PathBuf::from("/Applications")),
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::ProgramFiles)
            {
                return Some(path);
            }
            env.abs_var("ProgramFiles")
        }
    }
}

fn program_files_x86_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux | DirPlatform::MacOs => None,
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::ProgramFilesX86)
            {
                return Some(path);
            }
            env.abs_var("ProgramFiles(x86)")
        }
    }
}

fn system_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux | DirPlatform::MacOs => None,
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::System)
            {
                return Some(path);
            }
            windows_root(env).map(|w| join_platform_path(DirPlatform::Windows, &w, &["System32"]))
        }
    }
}

fn windows_dir_with(env: &DirEnv) -> Option<PathBuf> {
    match env.platform {
        DirPlatform::Linux | DirPlatform::MacOs => None,
        DirPlatform::Windows => {
            #[cfg(target_os = "windows")]
            if env.is_host()
                && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::Windows)
            {
                return Some(path);
            }
            windows_root(env)
        }
    }
}

fn windows_roaming_app_data(env: &DirEnv) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if env.is_host()
        && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::RoamingAppData)
    {
        return Some(path);
    }
    env.abs_var("APPDATA")
        .or_else(|| home_joined(env, &["AppData", "Roaming"]))
}

fn windows_local_app_data(env: &DirEnv) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if env.is_host()
        && let Some(path) = win_ffi::known_folder(&win_ffi::KnownFolder::LocalAppData)
    {
        return Some(path);
    }
    env.abs_var("LOCALAPPDATA")
        .or_else(|| home_joined(env, &["AppData", "Local"]))
}

fn windows_root(env: &DirEnv) -> Option<PathBuf> {
    env.abs_var("SystemRoot").or_else(|| env.abs_var("WINDIR"))
}

fn home_joined(env: &DirEnv, segments: &[&str]) -> Option<PathBuf> {
    let home = home_dir_with(env)?;
    Some(join_platform_path(env.platform, &home, segments))
}

fn join_platform_path(platform: DirPlatform, base: &std::path::Path, segments: &[&str]) -> PathBuf {
    let sep = match platform {
        DirPlatform::Linux | DirPlatform::MacOs => '/',
        DirPlatform::Windows => '\\',
    };
    let mut out = base.to_string_lossy().into_owned();
    for segment in segments {
        if !out.ends_with('/') && !out.ends_with('\\') {
            out.push(sep);
        }
        out.push_str(segment);
    }
    PathBuf::from(out)
}

fn xdg_user_dir(env: &DirEnv, key: &str, default_subdir: &str) -> Option<PathBuf> {
    if let Some(from_env) = env.abs_var(key) {
        return Some(from_env);
    }
    if let Some(config) = env.read_user_dirs_config()
        && let Some(home) = home_dir_with(env)
        && let Some(parsed) = parse_user_dirs_entry(&config, key, &home)
    {
        return Some(parsed);
    }
    home_joined(env, &[default_subdir])
}

fn parse_user_dirs_entry(content: &str, key: &str, home: &std::path::Path) -> Option<PathBuf> {
    let mut found = None;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let val = rhs.trim();
        let unquoted = val
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(val);

        let expanded = if let Some(rest) = unquoted.strip_prefix("$HOME") {
            if rest.is_empty() || rest.starts_with('/') {
                format!("{}{rest}", home.to_string_lossy())
            } else {
                continue;
            }
        } else if let Some(rest) = unquoted.strip_prefix("${HOME}") {
            if rest.is_empty() || rest.starts_with('/') {
                format!("{}{rest}", home.to_string_lossy())
            } else {
                continue;
            }
        } else {
            unquoted.to_owned()
        };

        if is_valid_abs_path(DirPlatform::Linux, &expanded) {
            found = Some(PathBuf::from(expanded));
        }
    }
    found
}

fn parse_xdg_path_list(
    platform: DirPlatform,
    raw: Option<&str>,
    defaults: &[&str],
) -> Vec<PathBuf> {
    if let Some(value) = raw {
        let entries: Vec<PathBuf> = value
            .split(':')
            .filter(|entry| is_valid_abs_path(platform, entry))
            .map(PathBuf::from)
            .collect();
        if !entries.is_empty() {
            return entries;
        }
    }
    defaults.iter().map(PathBuf::from).collect()
}

fn is_valid_abs_path(platform: DirPlatform, raw: &str) -> bool {
    if raw.is_empty() || raw.contains('\0') {
        return false;
    }
    match platform {
        DirPlatform::Linux | DirPlatform::MacOs => raw.starts_with('/'),
        DirPlatform::Windows => {
            let bytes = raw.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/')
            {
                return true;
            }
            raw.starts_with(r"\\") || raw.starts_with("//")
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_ffi {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr;

    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Fonts,
        FOLDERID_LocalAppData, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
        FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
        FOLDERID_RoamingAppData, FOLDERID_System, FOLDERID_Templates, FOLDERID_Videos,
        FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    };
    use windows_sys::core::{GUID, PWSTR};

    pub(super) enum KnownFolder {
        Profile,
        RoamingAppData,
        LocalAppData,
        ProgramData,
        Desktop,
        Documents,
        Downloads,
        Pictures,
        Music,
        Videos,
        Templates,
        Fonts,
        ProgramFiles,
        ProgramFilesX86,
        System,
        Windows,
    }

    impl KnownFolder {
        const fn guid(&self) -> &'static GUID {
            match self {
                Self::Profile => &FOLDERID_Profile,
                Self::RoamingAppData => &FOLDERID_RoamingAppData,
                Self::LocalAppData => &FOLDERID_LocalAppData,
                Self::ProgramData => &FOLDERID_ProgramData,
                Self::Desktop => &FOLDERID_Desktop,
                Self::Documents => &FOLDERID_Documents,
                Self::Downloads => &FOLDERID_Downloads,
                Self::Pictures => &FOLDERID_Pictures,
                Self::Music => &FOLDERID_Music,
                Self::Videos => &FOLDERID_Videos,
                Self::Templates => &FOLDERID_Templates,
                Self::Fonts => &FOLDERID_Fonts,
                Self::ProgramFiles => &FOLDERID_ProgramFiles,
                Self::ProgramFilesX86 => &FOLDERID_ProgramFilesX86,
                Self::System => &FOLDERID_System,
                Self::Windows => &FOLDERID_Windows,
            }
        }
    }

    struct CoTaskMemGuard(PWSTR);

    impl Drop for CoTaskMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `SHGetKnownFolderPath` via `CoTaskMemAlloc`.
                unsafe { CoTaskMemFree(self.0.cast()) };
            }
        }
    }

    pub(super) fn known_folder(folder: &KnownFolder) -> Option<PathBuf> {
        let mut raw: PWSTR = ptr::null_mut();
        // SAFETY: `folder.guid()` points to a static `GUID`, `raw` is a valid out-pointer,
        // and any allocated buffer is freed by `CoTaskMemGuard`.
        let hr = unsafe {
            SHGetKnownFolderPath(
                folder.guid(),
                KF_FLAG_DEFAULT as u32,
                ptr::null_mut(),
                &raw mut raw,
            )
        };
        let _guard = CoTaskMemGuard(raw);
        if hr < 0 || raw.is_null() {
            return None;
        }

        let mut len = 0usize;
        // SAFETY: `SHGetKnownFolderPath` guarantees a NUL-terminated UTF-16 string on success.
        while unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        if len == 0 {
            return None;
        }
        // SAFETY: `raw` is valid for `len` `u16` elements before the terminating NUL.
        let slice = unsafe { std::slice::from_raw_parts(raw, len) };
        Some(PathBuf::from(OsString::from_wide(slice)))
    }
}
