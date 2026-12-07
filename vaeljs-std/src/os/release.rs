//! Operating system release metadata and variant classification (`vael:os/release`).
//!
//! Provides [`release()`] for probing the host operating system alongside pure,
//! deterministic parsers for Linux (`/etc/os-release`), macOS
//! (`SystemVersion.plist`, XML and `bplist00`), FreeBSD (`uname` +
//! `/bin/freebsd-version`), and Windows (`RtlGetVersion` + `GetProductInfo` +
//! Registry `CurrentVersion` + `kernel32.dll` PE `VS_VERSIONINFO`).

use std::fmt;
use std::io::Read as _;
use std::path::Path;

const MAX_OS_METADATA_BYTES: u64 = 64 * 1024;

#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd")), allow(dead_code))]
pub(crate) fn read_bounded_utf8(path: &Path) -> std::io::Result<String> {
    let bytes = read_bounded_bytes(path, MAX_OS_METADATA_BYTES)?;
    String::from_utf8(bytes)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

pub(crate) fn read_bounded_bytes(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut buf)?;
    if (buf.len() as u64) > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "metadata file exceeds size limit",
        ));
    }
    Ok(buf)
}

/// Broad operating system role/variant classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OsVariant {
    /// Workstation or consumer desktop edition.
    Desktop,
    /// Server edition.
    Server,
    /// Active Directory / domain controller server role.
    DomainController,
    /// Variant could not be determined from available OS metadata.
    #[default]
    Unknown,
}

impl OsVariant {
    /// Returns the lowercase canonical string representation of this variant.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Server => "server",
            Self::DomainController => "domain-controller",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for OsVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured operating system release metadata returned by [`release()`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OsRelease {
    /// Lowercase operating system identifier (e.g. `"ubuntu"`, `"fedora"`, `"darwin"`, `"windows"`, `"freebsd"`).
    pub id: String,
    /// Closely related parent operating system identifiers from `ID_LIKE` (e.g. `["debian"]`).
    pub id_like: Vec<String>,
    /// Short operating system name (e.g. `"Ubuntu"`, `"macOS"`, `"Windows 11"`, `"FreeBSD"`).
    pub name: String,
    /// Human-readable display name (e.g. `"Ubuntu 24.04.1 LTS"`, `"Windows 11 Pro"`).
    pub pretty_name: String,
    /// Full version string (e.g. `"24.04.1 LTS (Noble Numbat)"`, `"14.5"`, `"10.0.22631"`).
    pub version: String,
    /// Short machine-comparable version identifier (e.g. `"24.04"`, `"14.5"`, `"11"`).
    pub version_id: String,
    /// Human-readable feature release label (e.g. `"24H2"` on Windows, `""` elsewhere).
    pub display_version: String,
    /// Release codename when available (e.g. `"noble"`, `"bookworm"`, `"Sonoma"`).
    pub codename: String,
    /// Build identifier or kernel release fallback (e.g. `"rolling"`, `"23F79"`, `"22631"`).
    pub build: String,
    /// Update Build Revision (e.g. `"4317"` on Windows, `""` elsewhere).
    pub ubr: String,
    /// Edition or variant label (e.g. `"Workstation Edition"`, `"Pro"`, `"Datacenter"`).
    pub edition: String,
    /// High-level OS variant classification.
    pub variant: OsVariant,
    /// Host kernel release string (e.g. `"6.8.0-45-generic"`, `"23.5.0"`, `"14.1-RELEASE"`, `"10.0.22631.4317"`).
    pub kernel_version: String,
    /// Normalized host CPU architecture (e.g. `"amd64"`, `"arm64"`, `"386"`).
    pub architecture: String,
}

/// Normalizes a raw `uname -m` or Rust target architecture string into OCI/Go-style names.
#[must_use]
pub fn normalize_architecture(raw: &str) -> String {
    match raw.trim() {
        "x86_64" | "amd64" | "AMD64" => String::from("amd64"),
        "aarch64" | "arm64" | "ARM64" => String::from("arm64"),
        "x86" | "i386" | "i486" | "i586" | "i686" => String::from("386"),
        "arm" | "armv7l" | "armv6l" => String::from("arm"),
        "riscv64" => String::from("riscv64"),
        "powerpc64le" | "ppc64le" => String::from("ppc64le"),
        "powerpc64" | "ppc64" => String::from("ppc64"),
        "s390x" => String::from("s390x"),
        "loongarch64" | "loong64" => String::from("loong64"),
        other => other.to_owned(),
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn probe_unix_uname() -> (String, String) {
    use std::ffi::CStr;

    // SAFETY: `utsname` is a plain C struct of fixed char arrays; zeroing is valid.
    let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: `uts` is valid writable memory for `libc::uname`.
    let rc = unsafe { libc::uname(&raw mut uts) };
    if rc != 0 {
        return (
            String::new(),
            normalize_architecture(std::env::consts::ARCH),
        );
    }
    // SAFETY: `uname` NUL-terminates `release` and `machine` on success.
    let rel = unsafe { CStr::from_ptr(uts.release.as_ptr()) }
        .to_string_lossy()
        .trim()
        .to_owned();
    // SAFETY: `uname` NUL-terminates `machine` on success.
    let mach = unsafe { CStr::from_ptr(uts.machine.as_ptr()) }
        .to_string_lossy()
        .trim()
        .to_owned();
    let arch = if mach.is_empty() {
        normalize_architecture(std::env::consts::ARCH)
    } else {
        normalize_architecture(&mach)
    };
    (rel, arch)
}

/// Probes the current host operating system and returns its [`OsRelease`] metadata.
#[must_use]
pub fn release() -> OsRelease {
    #[cfg(target_os = "linux")]
    {
        read_linux_os_release()
    }
    #[cfg(target_os = "macos")]
    {
        read_macos_os_release()
    }
    #[cfg(target_os = "freebsd")]
    {
        read_freebsd_os_release()
    }
    #[cfg(target_os = "windows")]
    {
        win_ffi::read_windows_os_release()
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "windows"
    )))]
    {
        read_generic_os_release()
    }
}

#[cfg(target_os = "linux")]
fn read_linux_os_release() -> OsRelease {
    let (uname_rel, arch) = probe_unix_uname();
    let proc_rel = read_bounded_utf8(Path::new("/proc/sys/kernel/osrelease"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let kernel_release = proc_rel.unwrap_or(uname_rel);
    let content = read_bounded_utf8(Path::new("/etc/os-release"))
        .or_else(|_| read_bounded_utf8(Path::new("/usr/lib/os-release")));

    let mut rel = match content {
        Ok(text) => parse_linux_os_release(&text, Some(&kernel_release)),
        Err(_) => OsRelease {
            id: String::from("linux"),
            name: String::from("Linux"),
            pretty_name: String::from("Linux"),
            build: kernel_release.clone(),
            kernel_version: kernel_release,
            ..OsRelease::default()
        },
    };
    rel.architecture = arch;
    rel
}

#[cfg(target_os = "freebsd")]
fn read_freebsd_os_release() -> OsRelease {
    let (uname_rel, arch) = probe_unix_uname();
    let freebsd_ver = read_bounded_utf8(Path::new("/bin/freebsd-version")).ok();
    let os_rel = read_bounded_utf8(Path::new("/etc/os-release"))
        .or_else(|_| read_bounded_utf8(Path::new("/usr/lib/os-release")))
        .ok();
    let mut rel = parse_freebsd_version(&uname_rel, freebsd_ver.as_deref(), os_rel.as_deref());
    rel.architecture = arch;
    rel
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "windows"
)))]
fn read_generic_os_release() -> OsRelease {
    #[cfg(unix)]
    let (kernel_version, architecture) = probe_unix_uname();
    #[cfg(not(unix))]
    let (kernel_version, architecture) = (
        String::new(),
        normalize_architecture(std::env::consts::ARCH),
    );

    if let Ok(text) = read_bounded_utf8(Path::new("/etc/os-release"))
        .or_else(|_| read_bounded_utf8(Path::new("/usr/lib/os-release")))
    {
        let mut rel = parse_linux_os_release(
            &text,
            (!kernel_version.is_empty()).then_some(kernel_version.as_str()),
        );
        rel.architecture = architecture;
        return rel;
    }
    let os = std::env::consts::OS;
    OsRelease {
        id: os.to_owned(),
        name: os.to_owned(),
        pretty_name: os.to_owned(),
        kernel_version,
        architecture,
        ..OsRelease::default()
    }
}

#[cfg(target_os = "macos")]
fn read_macos_os_release() -> OsRelease {
    let (kernel_version, architecture) = probe_unix_uname();
    let has_server_plist = Path::new("/System/Library/CoreServices/ServerVersion.plist").exists();
    let content = read_bounded_bytes(
        Path::new("/System/Library/CoreServices/SystemVersion.plist"),
        MAX_OS_METADATA_BYTES,
    )
    .or_else(|_| {
        read_bounded_bytes(
            Path::new("/System/Library/CoreServices/ServerVersion.plist"),
            MAX_OS_METADATA_BYTES,
        )
    });

    let mut rel = match content {
        Ok(bytes) => parse_macos_system_version_plist_bytes(&bytes, has_server_plist)
            .unwrap_or_else(|_| macos_fallback_release(has_server_plist)),
        Err(_) => macos_fallback_release(has_server_plist),
    };
    rel.kernel_version = kernel_version;
    rel.architecture = architecture;
    rel
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_fallback_release(has_server_plist: bool) -> OsRelease {
    OsRelease {
        id: String::from("darwin"),
        name: String::from("macOS"),
        pretty_name: if has_server_plist {
            String::from("macOS Server")
        } else {
            String::from("macOS")
        },
        edition: if has_server_plist {
            String::from("Server")
        } else {
            String::new()
        },
        variant: if has_server_plist {
            OsVariant::Server
        } else {
            OsVariant::Desktop
        },
        ..OsRelease::default()
    }
}

/// Parses Linux `/etc/os-release` (or `/usr/lib/os-release`) content into [`OsRelease`].
///
/// Unquotes double- and single-quoted values, handles backslash escapes inside
/// double quotes, extracts `ID_LIKE`, falls back to `kernel_release` for
/// `build` when `BUILD_ID` is empty, sets `kernel_version` from
/// `kernel_release`, and classifies [`OsVariant`].
#[must_use]
pub fn parse_linux_os_release(content: &str, kernel_release: Option<&str>) -> OsRelease {
    let mut id = String::new();
    let mut id_like_raw = String::new();
    let mut name = String::new();
    let mut pretty_name = String::new();
    let mut version = String::new();
    let mut version_id = String::new();
    let mut codename = String::new();
    let mut ubuntu_codename = String::new();
    let mut build_id = String::new();
    let mut variant_label = String::new();
    let mut variant_id = String::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let val = unquote_os_release_value(raw_val.trim());

        match key {
            "ID" => id = val,
            "ID_LIKE" => id_like_raw = val,
            "NAME" => name = val,
            "PRETTY_NAME" => pretty_name = val,
            "VERSION" => version = val,
            "VERSION_ID" => version_id = val,
            "VERSION_CODENAME" => codename = val,
            "UBUNTU_CODENAME" => ubuntu_codename = val,
            "BUILD_ID" => build_id = val,
            "VARIANT" => variant_label = val,
            "VARIANT_ID" => variant_id = val,
            _ => {}
        }
    }

    let id_like: Vec<String> = id_like_raw
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    if codename.is_empty() && !ubuntu_codename.is_empty() {
        codename = ubuntu_codename;
    }

    let trimmed_kernel = kernel_release
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();

    let build = if !build_id.is_empty() {
        build_id
    } else {
        trimmed_kernel.clone()
    };

    let edition = if variant_label.is_empty() {
        variant_id.clone()
    } else {
        variant_label.clone()
    };

    let variant = classify_linux_variant(&variant_id, &variant_label, &pretty_name, &name);

    OsRelease {
        id,
        id_like,
        name,
        pretty_name,
        version,
        version_id,
        display_version: String::new(),
        codename,
        build,
        ubr: String::new(),
        edition,
        variant,
        kernel_version: trimmed_kernel,
        architecture: String::new(),
    }
}

/// Parses FreeBSD `uname` release string, optional `/bin/freebsd-version` script
/// contents, and optional `/etc/os-release` contents into [`OsRelease`].
#[must_use]
pub fn parse_freebsd_version(
    uname_release: &str,
    freebsd_version_script: Option<&str>,
    os_release_content: Option<&str>,
) -> OsRelease {
    let kernel_ver = uname_release.trim().to_owned();
    let userland_ver = freebsd_version_script
        .and_then(extract_freebsd_userland_version)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| kernel_ver.clone());

    if let Some(os_rel) = os_release_content {
        let mut parsed = parse_linux_os_release(os_rel, Some(&kernel_ver));
        if parsed.id.is_empty() {
            parsed.id = String::from("freebsd");
        }
        if parsed.name.is_empty() {
            parsed.name = String::from("FreeBSD");
        }
        if parsed.version_id.is_empty() {
            parsed.version_id = userland_ver
                .split('-')
                .next()
                .unwrap_or("")
                .trim()
                .to_owned();
        }
        if parsed.version.is_empty() {
            parsed.version = userland_ver.clone();
        }
        if parsed.build.is_empty() || parsed.build == kernel_ver {
            parsed.build = userland_ver;
        }
        if parsed.pretty_name.is_empty() {
            parsed.pretty_name = if parsed.version.is_empty() {
                parsed.name.clone()
            } else {
                format!("{} {}", parsed.name, parsed.version)
            };
        }
        return parsed;
    }

    let version_id = userland_ver
        .split('-')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned();
    let pretty_name = if userland_ver.is_empty() {
        String::from("FreeBSD")
    } else {
        format!("FreeBSD {userland_ver}")
    };

    OsRelease {
        id: String::from("freebsd"),
        id_like: Vec::new(),
        name: String::from("FreeBSD"),
        pretty_name,
        version: userland_ver.clone(),
        version_id,
        display_version: String::new(),
        codename: String::new(),
        build: userland_ver,
        ubr: String::new(),
        edition: String::new(),
        variant: OsVariant::Unknown,
        kernel_version: kernel_ver,
        architecture: String::new(),
    }
}

fn extract_freebsd_userland_version(script: &str) -> Option<String> {
    for line in script.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("USERLAND_VERSION=") {
            return Some(unquote_os_release_value(val.trim()));
        }
    }
    None
}

fn unquote_os_release_value(raw: &str) -> String {
    if raw.len() >= 2 && raw.starts_with('"') {
        let mut out = String::with_capacity(raw.len() - 2);
        let mut chars = raw[1..].chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    if let Some(next) = chars.next() {
                        match next {
                            '\\' | '"' | '\'' | '$' | '`' => out.push(next),
                            'n' => out.push('\n'),
                            't' => out.push('\t'),
                            other => {
                                out.push('\\');
                                out.push(other);
                            }
                        }
                    } else {
                        out.push('\\');
                    }
                }
                '"' => break,
                other => out.push(other),
            }
        }
        return out;
    }

    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        return raw[1..raw.len() - 1].to_owned();
    }

    raw.to_owned()
}

fn classify_linux_variant(
    variant_id: &str,
    variant_label: &str,
    pretty_name: &str,
    name: &str,
) -> OsVariant {
    if let Some(v) = classify_variant_text(variant_id) {
        return v;
    }
    if let Some(v) = classify_variant_text(variant_label) {
        return v;
    }
    if let Some(v) = classify_variant_text(pretty_name) {
        return v;
    }
    if pretty_name.is_empty()
        && let Some(v) = classify_variant_text(name)
    {
        return v;
    }
    OsVariant::Unknown
}

fn classify_variant_text(text: &str) -> Option<OsVariant> {
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let mut is_server = false;
    let mut is_desktop = false;

    for token in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        match token {
            "server" | "datacenter" | "core" | "coreos" => is_server = true,
            "workstation" | "desktop" | "silverblue" | "kinoite" | "kde" | "gnome" => {
                is_desktop = true;
            }
            _ => {}
        }
    }

    if is_server {
        Some(OsVariant::Server)
    } else if is_desktop {
        Some(OsVariant::Desktop)
    } else {
        None
    }
}

/// Parses macOS `SystemVersion.plist` XML or binary `bplist00` bytes into
/// [`OsRelease`] using [`crate::darwin::plist`].
///
/// # Errors
///
/// Returns [`crate::darwin::plist::PlistError`] if `content` is not a valid
/// XML or `bplist00` property list or its root value is not a dictionary.
pub fn parse_macos_system_version_plist_bytes(
    content: &[u8],
    has_server_plist: bool,
) -> Result<OsRelease, crate::darwin::plist::PlistError> {
    let value = crate::darwin::plist::parse_plist(content)?;
    let dict = value.as_dict().ok_or_else(|| {
        crate::darwin::plist::PlistError::InvalidFormat(
            "SystemVersion.plist root must be a <dict>".to_owned(),
        )
    })?;

    let product_name = dict
        .get("ProductName")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let product_version = dict
        .get("ProductVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let user_visible_version = dict
        .get("ProductUserVisibleVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let product_build_version = dict
        .get("ProductBuildVersion")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();

    let name = if product_name.is_empty() {
        String::from("macOS")
    } else {
        product_name
    };
    let version_id = if product_version.is_empty() {
        user_visible_version
    } else {
        product_version
    };
    let codename = macos_codename(&version_id).to_owned();
    let variant = if has_server_plist {
        OsVariant::Server
    } else {
        OsVariant::Desktop
    };
    let edition = if has_server_plist {
        String::from("Server")
    } else {
        String::new()
    };

    let mut pretty_name = name.clone();
    if has_server_plist && !pretty_name.to_ascii_lowercase().contains("server") {
        pretty_name.push_str(" Server");
    }
    if !version_id.is_empty() {
        pretty_name.push(' ');
        pretty_name.push_str(&version_id);
    }

    Ok(OsRelease {
        id: String::from("darwin"),
        id_like: Vec::new(),
        name,
        pretty_name,
        version: version_id.clone(),
        version_id,
        display_version: String::new(),
        codename,
        build: product_build_version,
        ubr: String::new(),
        edition,
        variant,
        kernel_version: String::new(),
        architecture: String::new(),
    })
}

/// Parses macOS `SystemVersion.plist` XML into [`OsRelease`].
///
/// Sets `id` to `"darwin"`, extracts `ProductName`, `ProductVersion` (with
/// `ProductUserVisibleVersion` fallback), and `ProductBuildVersion`, and sets
/// `variant` to [`OsVariant::Server`] when `has_server_plist` is `true` or
/// [`OsVariant::Desktop`] otherwise.
#[must_use]
pub fn parse_macos_system_version_plist(plist_xml: &str, has_server_plist: bool) -> OsRelease {
    parse_macos_system_version_plist_bytes(plist_xml.as_bytes(), has_server_plist)
        .unwrap_or_else(|_| macos_fallback_release(has_server_plist))
}

fn macos_codename(version: &str) -> &'static str {
    let mut parts = version.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    match major {
        "26" => "Tahoe",
        "15" => "Sequoia",
        "14" => "Sonoma",
        "13" => "Ventura",
        "12" => "Monterey",
        "11" => "Big Sur",
        "10" => match minor {
            "15" => "Catalina",
            "14" => "Mojave",
            "13" => "High Sierra",
            "12" => "Sierra",
            _ => "",
        },
        _ => "",
    }
}

/// Registry fields read from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowsRegistryRelease {
    /// `DisplayVersion` (or `ReleaseId` fallback), e.g. `"24H2"`.
    pub display_version: String,
    /// `UBR` (Update Build Revision) formatted as decimal string, e.g. `"4317"`.
    pub ubr: String,
    /// `EditionID`, e.g. `"Professional"`, `"Enterprise"`.
    pub edition_id: String,
    /// `CurrentBuildNumber`, e.g. `"22631"`.
    pub current_build_number: String,
    /// `ProductName`, e.g. `"Windows 10 Pro"`.
    pub product_name: String,
}

/// Classifies Windows OS version numbers, `OSVERSIONINFOEXW.wProductType`, and
/// `GetProductInfo` product type code into [`OsRelease`].
///
/// `product_type` follows Windows `VER_NT_*` constants (`1` = Workstation,
/// `2` = Domain Controller, `3` = Server).
#[must_use]
pub fn classify_windows_release(
    major: u32,
    minor: u32,
    build: u32,
    product_type: u8,
    product_info: u32,
) -> OsRelease {
    let variant = match product_type {
        1 => OsVariant::Desktop,
        2 => OsVariant::DomainController,
        3 => OsVariant::Server,
        _ => OsVariant::Unknown,
    };

    let is_server_family = matches!(variant, OsVariant::Server | OsVariant::DomainController);
    let (name, version_id) = if is_server_family {
        classify_windows_server_version(major, minor, build)
    } else {
        classify_windows_client_version(major, minor, build)
    };

    let edition = windows_edition_name(product_info).to_owned();
    let pretty_name = if edition.is_empty() {
        name.clone()
    } else {
        format!("{name} {edition}")
    };

    OsRelease {
        id: String::from("windows"),
        id_like: Vec::new(),
        name,
        pretty_name,
        version: format!("{major}.{minor}.{build}"),
        version_id,
        display_version: String::new(),
        codename: String::new(),
        build: build.to_string(),
        ubr: String::new(),
        edition,
        variant,
        kernel_version: format!("{major}.{minor}.{build}"),
        architecture: String::new(),
    }
}

/// Merges Windows `RtlGetVersion`, `GetProductInfo`, Registry `CurrentVersion`,
/// and `kernel32.dll` PE `VS_VERSIONINFO` into a single authoritative [`OsRelease`].
///
/// Even when `RtlGetVersion` is shimmed by app-compatibility layers, `kernel32.dll`
/// `VS_FIXEDFILEINFO` and Registry `CurrentBuildNumber`/`UBR` provide the true
/// OS version, build, UBR, and architecture.
#[must_use]
pub fn merge_windows_release(
    rtl: Option<(u32, u32, u32, u8)>,
    product_info: u32,
    reg: &WindowsRegistryRelease,
    pe: Option<&crate::win32::pe::PeVersionInfo>,
) -> OsRelease {
    let pe_parts = pe.and_then(|p| p.fixed).map(|f| f.file_version_parts());
    let reg_build = reg.current_build_number.trim().parse::<u32>().ok();

    let (rtl_maj, rtl_min, rtl_build, product_type) = rtl.unwrap_or((10, 0, 0, 0));

    // Prefer `kernel32.dll` PE fixed version when present because app-compat
    // shims can downgrade `RtlGetVersion` or `GetVersionEx`.
    let (major, minor, build, pe_ubr) = match pe_parts {
        Some((pmaj, pmin, pbld, pubr)) if pmaj >= 6 && pbld > 0 => (
            u32::from(pmaj),
            u32::from(pmin),
            u32::from(pbld).max(reg_build.unwrap_or(0)),
            Some(pubr),
        ),
        _ => (
            rtl_maj,
            rtl_min,
            reg_build.unwrap_or(rtl_build).max(rtl_build),
            None,
        ),
    };

    let mut rel = if major > 0 && build > 0 {
        classify_windows_release(major, minor, build, product_type, product_info)
    } else {
        OsRelease {
            id: String::from("windows"),
            name: if reg.product_name.is_empty() {
                String::from("Windows")
            } else {
                reg.product_name.clone()
            },
            pretty_name: if reg.product_name.is_empty() {
                String::from("Windows")
            } else {
                reg.product_name.clone()
            },
            build: reg.current_build_number.clone(),
            ..OsRelease::default()
        }
    };

    rel.display_version = reg.display_version.clone();
    rel.ubr = if !reg.ubr.is_empty() {
        reg.ubr.clone()
    } else if let Some(pubr) = pe_ubr {
        pubr.to_string()
    } else {
        String::new()
    };

    if rel.edition.is_empty() && !reg.edition_id.is_empty() {
        rel.edition = reg.edition_id.clone();
        if !rel.pretty_name.contains(&rel.edition) {
            rel.pretty_name = format!("{} {}", rel.name, rel.edition);
        }
    }

    if major > 0 && build > 0 {
        rel.kernel_version = if rel.ubr.is_empty() {
            format!("{major}.{minor}.{build}")
        } else {
            format!("{major}.{minor}.{build}.{}", rel.ubr)
        };
    }

    rel.architecture = pe
        .map(|p| p.machine_arch)
        .filter(|a| *a != "unknown")
        .map(str::to_owned)
        .unwrap_or_else(|| normalize_architecture(std::env::consts::ARCH));

    rel
}

fn classify_windows_client_version(major: u32, minor: u32, build: u32) -> (String, String) {
    match (major, minor) {
        (10, 0) if build >= 22000 => (String::from("Windows 11"), String::from("11")),
        (10, 0) => (String::from("Windows 10"), String::from("10")),
        (6, 3) => (String::from("Windows 8.1"), String::from("8.1")),
        (6, 2) => (String::from("Windows 8"), String::from("8")),
        (6, 1) => (String::from("Windows 7"), String::from("7")),
        (6, 0) => (String::from("Windows Vista"), String::from("6.0")),
        _ => (
            format!("Windows {major}.{minor}"),
            format!("{major}.{minor}"),
        ),
    }
}

fn classify_windows_server_version(major: u32, minor: u32, build: u32) -> (String, String) {
    match (major, minor) {
        (10, 0) if build >= 26100 => (String::from("Windows Server 2025"), String::from("2025")),
        (10, 0) if build >= 20348 => (String::from("Windows Server 2022"), String::from("2022")),
        (10, 0) if build >= 17763 => (String::from("Windows Server 2019"), String::from("2019")),
        (10, 0) if build >= 14393 => (String::from("Windows Server 2016"), String::from("2016")),
        (10, 0) => (String::from("Windows Server"), String::from("10")),
        (6, 3) => (
            String::from("Windows Server 2012 R2"),
            String::from("2012 R2"),
        ),
        (6, 2) => (String::from("Windows Server 2012"), String::from("2012")),
        (6, 1) => (
            String::from("Windows Server 2008 R2"),
            String::from("2008 R2"),
        ),
        (6, 0) => (String::from("Windows Server 2008"), String::from("2008")),
        _ => (
            format!("Windows Server {major}.{minor}"),
            format!("{major}.{minor}"),
        ),
    }
}

const fn windows_edition_name(product_info: u32) -> &'static str {
    match product_info {
        2 => "Home Basic",
        3 => "Home Premium",
        4 | 10 => "Enterprise",
        5 => "Home Basic N",
        6 => "Business",
        7 => "Standard",
        8 => "Datacenter",
        12 => "Datacenter Core",
        13 => "Standard Core",
        14 => "Enterprise Core",
        27 => "Enterprise N",
        48 => "Pro",
        49 => "Pro N",
        79 => "Standard Evaluation",
        80 => "Datacenter Evaluation",
        98 => "Home N",
        99 => "Home China",
        100 => "Home Single Language",
        101 => "Home",
        121 => "Education",
        122 => "Education N",
        125 => "Enterprise LTSC",
        161 => "Pro for Workstations",
        162 => "Pro for Workstations N",
        164 => "Pro Education",
        407 => "Datacenter: Azure Edition",
        408 => "Datacenter Core: Azure Edition",
        _ => "",
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_ffi {
    use core::mem::size_of;
    use std::path::PathBuf;
    use std::ptr;

    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, STATUS_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetProductInfo, GetSystemDirectoryW, OSVERSIONINFOEXW, OSVERSIONINFOW,
    };

    use super::{OsRelease, WindowsRegistryRelease, merge_windows_release, read_bounded_bytes};
    use crate::win32::pe::{MAX_PE_BYTES, parse_pe_version};

    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was opened via `RegOpenKeyExW`.
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    fn str_to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn read_reg_string(hkey: HKEY, value_name: &str) -> Option<String> {
        let wide_name = str_to_wide_z(value_name);
        let mut reg_type: u32 = 0;
        let mut byte_len: u32 = 0;
        // SAFETY: Querying size of a `REG_SZ` registry value.
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                ptr::null(),
                &raw mut reg_type,
                ptr::null_mut(),
                &raw mut byte_len,
            )
        };
        if rc != ERROR_SUCCESS || reg_type != REG_SZ || byte_len == 0 || byte_len > 4096 {
            return None;
        }
        let mut buf = vec![0u8; byte_len as usize];
        // SAFETY: `buf` has exact `byte_len` capacity for `RegQueryValueExW`.
        let rc2 = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                ptr::null(),
                &raw mut reg_type,
                buf.as_mut_ptr(),
                &raw mut byte_len,
            )
        };
        if rc2 != ERROR_SUCCESS || reg_type != REG_SZ {
            return None;
        }
        let usable = (byte_len as usize).min(buf.len());
        let units: Vec<u16> = buf[..usable]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    fn read_reg_dword(hkey: HKEY, value_name: &str) -> Option<u32> {
        let wide_name = str_to_wide_z(value_name);
        let mut reg_type: u32 = 0;
        let mut val: u32 = 0;
        let mut byte_len: u32 = size_of::<u32>() as u32;
        // SAFETY: Reading a 4-byte `REG_DWORD` into `val`.
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                ptr::null(),
                &raw mut reg_type,
                (&raw mut val).cast::<u8>(),
                &raw mut byte_len,
            )
        };
        if rc == ERROR_SUCCESS && reg_type == REG_DWORD && byte_len == 4 {
            Some(val)
        } else {
            None
        }
    }

    fn read_registry_current_version() -> WindowsRegistryRelease {
        let subkey = str_to_wide_z(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let mut hkey: HKEY = ptr::null_mut();
        // SAFETY: `subkey` is NUL-terminated UTF-16; `hkey` is wrapped in `RegKeyGuard`.
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                0,
                KEY_READ,
                &raw mut hkey,
            )
        };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return WindowsRegistryRelease::default();
        }
        let _guard = RegKeyGuard(hkey);

        let display_version = read_reg_string(hkey, "DisplayVersion")
            .or_else(|| read_reg_string(hkey, "ReleaseId"))
            .unwrap_or_default();
        let ubr = read_reg_dword(hkey, "UBR")
            .map(|v| v.to_string())
            .unwrap_or_default();
        let edition_id = read_reg_string(hkey, "EditionID").unwrap_or_default();
        let current_build_number = read_reg_string(hkey, "CurrentBuildNumber").unwrap_or_default();
        let product_name = read_reg_string(hkey, "ProductName").unwrap_or_default();

        WindowsRegistryRelease {
            display_version,
            ubr,
            edition_id,
            current_build_number,
            product_name,
        }
    }

    fn read_kernel32_pe_version() -> Option<crate::win32::pe::PeVersionInfo> {
        let mut buf = vec![0u16; 512];
        // SAFETY: `buf` is valid writable UTF-16 buffer of 512 code units.
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return None;
        }
        let sys_dir = String::from_utf16_lossy(&buf[..len]);
        let kernel32 = PathBuf::from(sys_dir).join("kernel32.dll");
        let bytes = read_bounded_bytes(&kernel32, MAX_PE_BYTES as u64).ok()?;
        parse_pe_version(&bytes).ok()
    }

    pub(super) fn read_windows_os_release() -> OsRelease {
        let mut info = OSVERSIONINFOEXW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
            ..Default::default()
        };

        // SAFETY: `info` is properly initialized with `dwOSVersionInfoSize` set to
        // `size_of::<OSVERSIONINFOEXW>()`, which `RtlGetVersion` inspects to write
        // the extended version structure.
        let status = unsafe { RtlGetVersion((&raw mut info).cast::<OSVERSIONINFOW>()) };
        let rtl = (status == STATUS_SUCCESS).then_some((
            info.dwMajorVersion,
            info.dwMinorVersion,
            info.dwBuildNumber,
            info.wProductType,
        ));

        let mut product_info: u32 = 0;
        if let Some((maj, min, _, _)) = rtl {
            // SAFETY: `product_info` is a valid aligned out-pointer for `GetProductInfo`.
            let ok = unsafe {
                GetProductInfo(
                    maj,
                    min,
                    u32::from(info.wServicePackMajor),
                    u32::from(info.wServicePackMinor),
                    &raw mut product_info,
                )
            };
            if ok == 0 {
                product_info = 0;
            }
        }

        let reg = read_registry_current_version();
        let pe = read_kernel32_pe_version();
        merge_windows_release(rtl, product_info, &reg, pe.as_ref())
    }
}
