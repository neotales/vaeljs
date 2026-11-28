//! Operating system release metadata and variant classification (`vael:os` v2).
//!
//! Provides [`release()`] for probing the host operating system alongside pure,
//! deterministic parsers for Linux (`/etc/os-release`), macOS
//! (`SystemVersion.plist`), and Windows (`RtlGetVersion` + `GetProductInfo`).

use std::fmt;
use std::io::Read as _;
use std::path::Path;

const MAX_OS_METADATA_BYTES: u64 = 64 * 1024;

pub(crate) fn read_bounded_utf8(path: &Path) -> std::io::Result<String> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(MAX_OS_METADATA_BYTES + 1).read_to_end(&mut buf)?;
    if (buf.len() as u64) > MAX_OS_METADATA_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "metadata file exceeds 64 KiB limit",
        ));
    }
    String::from_utf8(buf).map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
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
    /// Lowercase operating system identifier (e.g. `"ubuntu"`, `"fedora"`, `"darwin"`, `"windows"`).
    pub id: String,
    /// Short operating system name (e.g. `"Ubuntu"`, `"macOS"`, `"Windows 11"`).
    pub name: String,
    /// Human-readable display name (e.g. `"Ubuntu 24.04.1 LTS"`, `"Windows 11 Pro"`).
    pub pretty_name: String,
    /// Full version string (e.g. `"24.04.1 LTS (Noble Numbat)"`, `"14.5"`, `"10.0.22631"`).
    pub version: String,
    /// Short machine-comparable version identifier (e.g. `"24.04"`, `"14.5"`, `"11"`).
    pub version_id: String,
    /// Release codename when available (e.g. `"noble"`, `"bookworm"`, `"Sonoma"`).
    pub codename: String,
    /// Build identifier or kernel release fallback (e.g. `"rolling"`, `"23F79"`, `"22631"`).
    pub build: String,
    /// Edition or variant label (e.g. `"Workstation Edition"`, `"Pro"`, `"Datacenter"`).
    pub edition: String,
    /// High-level OS variant classification.
    pub variant: OsVariant,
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
    #[cfg(target_os = "windows")]
    {
        win_ffi::read_windows_os_release()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        read_generic_unix_os_release()
    }
}

#[cfg(target_os = "linux")]
fn read_linux_os_release() -> OsRelease {
    let kernel_release = read_bounded_utf8(Path::new("/proc/sys/kernel/osrelease")).ok();
    let content = read_bounded_utf8(Path::new("/etc/os-release"))
        .or_else(|_| read_bounded_utf8(Path::new("/usr/lib/os-release")));

    match content {
        Ok(text) => parse_linux_os_release(&text, kernel_release.as_deref()),
        Err(_) => OsRelease {
            id: String::from("linux"),
            name: String::from("Linux"),
            pretty_name: String::from("Linux"),
            build: kernel_release.as_deref().map_or("", str::trim).to_owned(),
            ..OsRelease::default()
        },
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn read_generic_unix_os_release() -> OsRelease {
    if let Ok(text) = read_bounded_utf8(Path::new("/etc/os-release"))
        .or_else(|_| read_bounded_utf8(Path::new("/usr/lib/os-release")))
    {
        return parse_linux_os_release(&text, None);
    }
    let os = std::env::consts::OS;
    OsRelease {
        id: os.to_owned(),
        name: os.to_owned(),
        pretty_name: os.to_owned(),
        ..OsRelease::default()
    }
}

#[cfg(target_os = "macos")]
fn read_macos_os_release() -> OsRelease {
    let has_server_plist = Path::new("/System/Library/CoreServices/ServerVersion.plist").exists();
    let content = read_bounded_utf8(Path::new(
        "/System/Library/CoreServices/SystemVersion.plist",
    ))
    .or_else(|_| {
        read_bounded_utf8(Path::new(
            "/System/Library/CoreServices/ServerVersion.plist",
        ))
    });

    match content {
        Ok(xml) => parse_macos_system_version_plist(&xml, has_server_plist),
        Err(_) => OsRelease {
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
        },
    }
}

/// Parses Linux `/etc/os-release` (or `/usr/lib/os-release`) content into [`OsRelease`].
///
/// Unquotes double- and single-quoted values, handles backslash escapes inside
/// double quotes, extracts standard `os-release` fields, falls back to
/// `kernel_release` for `build` when `BUILD_ID` is empty, and classifies
/// [`OsVariant`].
#[must_use]
pub fn parse_linux_os_release(content: &str, kernel_release: Option<&str>) -> OsRelease {
    let mut id = String::new();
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

    if codename.is_empty() && !ubuntu_codename.is_empty() {
        codename = ubuntu_codename;
    }

    let build = if !build_id.is_empty() {
        build_id
    } else if let Some(kernel) = kernel_release.map(str::trim).filter(|s| !s.is_empty()) {
        kernel.to_owned()
    } else {
        String::new()
    };

    let edition = if variant_label.is_empty() {
        variant_id.clone()
    } else {
        variant_label.clone()
    };

    let variant = classify_linux_variant(&variant_id, &variant_label, &pretty_name, &name);

    OsRelease {
        id,
        name,
        pretty_name,
        version,
        version_id,
        codename,
        build,
        edition,
        variant,
    }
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

/// Parses macOS `SystemVersion.plist` XML into [`OsRelease`].
///
/// Sets `id` to `"darwin"`, extracts `ProductName`, `ProductVersion` (with
/// `ProductUserVisibleVersion` fallback), and `ProductBuildVersion`, and sets
/// `variant` to [`OsVariant::Server`] when `has_server_plist` is `true` or
/// [`OsVariant::Desktop`] otherwise.
#[must_use]
pub fn parse_macos_system_version_plist(plist_xml: &str, has_server_plist: bool) -> OsRelease {
    let mut product_name = String::new();
    let mut product_version = String::new();
    let mut user_visible_version = String::new();
    let mut product_build_version = String::new();

    for (key, value) in parse_plist_string_dict(plist_xml) {
        match key.as_str() {
            "ProductName" => product_name = value,
            "ProductVersion" => product_version = value,
            "ProductUserVisibleVersion" => user_visible_version = value,
            "ProductBuildVersion" => product_build_version = value,
            _ => {}
        }
    }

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

    OsRelease {
        id: String::from("darwin"),
        name,
        pretty_name,
        version: version_id.clone(),
        version_id,
        codename,
        build: product_build_version,
        edition,
        variant,
    }
}

fn parse_plist_string_dict(xml: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut rest = xml;
    let mut pending_key: Option<String> = None;

    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if let Some(after_comment) = rest.strip_prefix("<!--") {
            if let Some(end) = after_comment.find("-->") {
                rest = &after_comment[end + 3..];
                continue;
            }
            break;
        }
        let Some(tag_end) = rest.find('>') else {
            break;
        };
        let tag = &rest[1..tag_end];
        rest = &rest[tag_end + 1..];

        if tag == "key" {
            if let Some(close) = rest.find("</key>") {
                let key = unescape_xml(rest[..close].trim());
                pending_key = Some(key);
                rest = &rest[close + "</key>".len()..];
            }
        } else if tag == "string" {
            if let Some(close) = rest.find("</string>") {
                let val = unescape_xml(rest[..close].trim());
                if let Some(key) = pending_key.take() {
                    pairs.push((key, val));
                }
                rest = &rest[close + "</string>".len()..];
            }
        } else if !tag.starts_with('/') && !tag.starts_with('?') && !tag.starts_with('!') {
            // Any non-string value tag clears the pending key.
            if tag != "plist" && tag != "dict" {
                pending_key = None;
            }
        }
    }

    pairs
}

fn unescape_xml(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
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
        name,
        pretty_name,
        version: format!("{major}.{minor}.{build}"),
        version_id,
        codename: String::new(),
        build: build.to_string(),
        edition,
        variant,
    }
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

    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::Foundation::STATUS_SUCCESS;
    use windows_sys::Win32::System::SystemInformation::{
        GetProductInfo, OSVERSIONINFOEXW, OSVERSIONINFOW,
    };

    use super::{OsRelease, classify_windows_release};

    pub(super) fn read_windows_os_release() -> OsRelease {
        let mut info = OSVERSIONINFOEXW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
            ..Default::default()
        };

        // SAFETY: `info` is properly initialized with `dwOSVersionInfoSize` set to
        // `size_of::<OSVERSIONINFOEXW>()`, which `RtlGetVersion` inspects to write
        // the extended version structure.
        let status = unsafe { RtlGetVersion((&raw mut info).cast::<OSVERSIONINFOW>()) };
        if status != STATUS_SUCCESS {
            return OsRelease {
                id: String::from("windows"),
                name: String::from("Windows"),
                pretty_name: String::from("Windows"),
                ..OsRelease::default()
            };
        }

        let mut product_info: u32 = 0;
        // SAFETY: `product_info` is a valid aligned out-pointer for `GetProductInfo`.
        let ok = unsafe {
            GetProductInfo(
                info.dwMajorVersion,
                info.dwMinorVersion,
                u32::from(info.wServicePackMajor),
                u32::from(info.wServicePackMinor),
                &raw mut product_info,
            )
        };
        if ok == 0 {
            product_info = 0;
        }

        classify_windows_release(
            info.dwMajorVersion,
            info.dwMinorVersion,
            info.dwBuildNumber,
            info.wProductType,
            product_info,
        )
    }
}
