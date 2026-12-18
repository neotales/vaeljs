use std::collections::BTreeMap;

use vaeljs_std::darwin::plist::{PlistValue, to_binary};
use vaeljs_std::os::{
    OsVariant, WindowsRegistryRelease, classify_windows_release, merge_windows_release,
    parse_freebsd_version, parse_linux_os_release, parse_macos_system_version_plist,
    parse_macos_system_version_plist_bytes, release,
};
use vaeljs_std::win32::pe::{PeVersionInfo, VsFixedFileInfo};

#[test]
fn parses_ubuntu_desktop_and_server() {
    let desktop_os_release = r#"
PRETTY_NAME="Ubuntu 24.04.1 LTS"
NAME="Ubuntu"
VERSION_ID="24.04"
VERSION="24.04.1 LTS (Noble Numbat)"
VERSION_CODENAME=noble
ID=ubuntu
ID_LIKE=debian
VARIANT_ID=desktop
VARIANT="Desktop"
"#;
    let parsed_desktop = parse_linux_os_release(desktop_os_release, Some("6.8.0-45-generic\n"));
    assert_eq!(parsed_desktop.id, "ubuntu");
    assert_eq!(parsed_desktop.id_like, vec!["debian"]);
    assert_eq!(parsed_desktop.name, "Ubuntu");
    assert_eq!(parsed_desktop.pretty_name, "Ubuntu 24.04.1 LTS");
    assert_eq!(parsed_desktop.version, "24.04.1 LTS (Noble Numbat)");
    assert_eq!(parsed_desktop.version_id, "24.04");
    assert_eq!(parsed_desktop.codename, "noble");
    assert_eq!(parsed_desktop.build, "6.8.0-45-generic");
    assert_eq!(parsed_desktop.kernel_version, "6.8.0-45-generic");
    assert_eq!(parsed_desktop.edition, "Desktop");
    assert_eq!(parsed_desktop.variant, OsVariant::Desktop);
    assert_eq!(parsed_desktop.variant.as_str(), "desktop");

    let server_os_release = r#"
PRETTY_NAME="Ubuntu 24.04 LTS Server"
NAME="Ubuntu"
VERSION_ID="24.04"
VERSION="24.04 LTS (Noble Numbat)"
UBUNTU_CODENAME=noble
ID=ubuntu
"#;
    let parsed_server = parse_linux_os_release(server_os_release, Some("6.8.0-server"));
    assert_eq!(parsed_server.codename, "noble");
    assert_eq!(parsed_server.build, "6.8.0-server");
    assert_eq!(parsed_server.variant, OsVariant::Server);
    assert_eq!(parsed_server.variant.as_str(), "server");
}

#[test]
fn parses_fedora_workstation_server_and_silverblue() {
    let workstation = r#"
NAME="Fedora Linux"
VERSION="40 (Workstation Edition)"
ID=fedora
VERSION_ID=40
PRETTY_NAME="Fedora Linux 40 (Workstation Edition)"
VARIANT="Workstation Edition"
VARIANT_ID=workstation
"#;
    let ws = parse_linux_os_release(workstation, Some("6.10.3-200.fc40.x86_64"));
    assert_eq!(ws.id, "fedora");
    assert_eq!(ws.version_id, "40");
    assert_eq!(ws.edition, "Workstation Edition");
    assert_eq!(ws.variant, OsVariant::Desktop);

    let server = r#"
NAME="Fedora Linux"
VERSION="40 (Server Edition)"
ID=fedora
VERSION_ID=40
PRETTY_NAME="Fedora Linux 40 (Server Edition)"
VARIANT="Server Edition"
VARIANT_ID=server
"#;
    let srv = parse_linux_os_release(server, None);
    assert_eq!(srv.edition, "Server Edition");
    assert_eq!(srv.variant, OsVariant::Server);

    let silverblue = r#"
NAME="Fedora Linux"
VERSION="40.20240801.0 (Silverblue)"
ID=fedora
VERSION_ID=40
PRETTY_NAME="Fedora Linux 40.20240801.0 (Silverblue)"
VARIANT="Silverblue"
VARIANT_ID=silverblue
OSTREE_VERSION='40.20240801.0'
"#;
    let sb = parse_linux_os_release(silverblue, None);
    assert_eq!(sb.variant, OsVariant::Desktop);
}

#[test]
fn parses_alpine_debian_rhel_and_arch() {
    let alpine = r#"
NAME="Alpine Linux"
ID=alpine
VERSION_ID=3.20.3
PRETTY_NAME="Alpine Linux v3.20"
"#;
    let parsed_alpine = parse_linux_os_release(alpine, Some("6.6.50-0-virt"));
    assert_eq!(parsed_alpine.id, "alpine");
    assert_eq!(parsed_alpine.version_id, "3.20.3");
    assert_eq!(parsed_alpine.build, "6.6.50-0-virt");
    assert_eq!(parsed_alpine.variant, OsVariant::Unknown);

    let debian = r#"
PRETTY_NAME="Debian GNU/Linux 12 (bookworm)"
NAME="Debian GNU/Linux"
VERSION_ID="12"
VERSION="12 (bookworm)"
VERSION_CODENAME=bookworm
ID=debian
"#;
    let parsed_debian = parse_linux_os_release(debian, None);
    assert_eq!(parsed_debian.id, "debian");
    assert_eq!(parsed_debian.codename, "bookworm");
    assert_eq!(parsed_debian.variant, OsVariant::Unknown);

    let rhel = r#"
NAME="Red Hat Enterprise Linux"
VERSION="9.4 (Plow)"
ID="rhel"
VERSION_ID="9.4"
PRETTY_NAME="Red Hat Enterprise Linux 9.4 (Plow)"
VARIANT="Server"
"#;
    let parsed_rhel = parse_linux_os_release(rhel, None);
    assert_eq!(parsed_rhel.id, "rhel");
    assert_eq!(parsed_rhel.version_id, "9.4");
    assert_eq!(parsed_rhel.edition, "Server");
    assert_eq!(parsed_rhel.variant, OsVariant::Server);

    let arch = r#"
NAME="Arch Linux"
PRETTY_NAME="Arch Linux"
ID=arch
BUILD_ID=rolling
"#;
    let parsed_arch = parse_linux_os_release(arch, Some("6.11.1-arch1-1"));
    assert_eq!(parsed_arch.id, "arch");
    assert_eq!(parsed_arch.build, "rolling");
    assert_eq!(parsed_arch.version_id, "");
    assert_eq!(parsed_arch.variant, OsVariant::Unknown);
}

#[test]
fn handles_quoted_escapes_comments_and_missing_fields() {
    let content = r#"
# Leading comment
   
ID = 'custom-os'
NAME="Custom \"Quoted\" \\ OS \$1 \`test\`"
PRETTY_NAME='Literal \n $HOME Name'
BUILD_ID=
VARIANT_ID=kde
"#;
    let parsed = parse_linux_os_release(content, Some("6.1.0"));
    assert_eq!(parsed.id, "custom-os");
    assert_eq!(parsed.name, r#"Custom "Quoted" \ OS $1 `test`"#);
    assert_eq!(parsed.pretty_name, r"Literal \n $HOME Name");
    assert_eq!(parsed.build, "6.1.0");
    assert_eq!(parsed.edition, "kde");
    assert_eq!(parsed.variant, OsVariant::Desktop);

    let empty = parse_linux_os_release("", None);
    assert_eq!(empty.id, "");
    assert_eq!(empty.name, "");
    assert_eq!(empty.build, "");
    assert_eq!(empty.variant, OsVariant::Unknown);
    assert_eq!(empty.variant.as_str(), "unknown");
}

#[test]
fn parses_macos_system_version_plist_desktop_and_server() {
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<!-- SystemVersion metadata -->
	<key>ProductBuildVersion</key>
	<string>23F79</string>
	<key>ProductName</key>
	<string>macOS</string>
	<key>ProductUserVisibleVersion</key>
	<string>14.5</string>
	<key>ProductVersion</key>
	<string>14.5</string>
</dict>
</plist>
"#;
    let desktop = parse_macos_system_version_plist(plist, false);
    assert_eq!(desktop.id, "darwin");
    assert_eq!(desktop.name, "macOS");
    assert_eq!(desktop.pretty_name, "macOS 14.5");
    assert_eq!(desktop.version, "14.5");
    assert_eq!(desktop.version_id, "14.5");
    assert_eq!(desktop.codename, "Sonoma");
    assert_eq!(desktop.build, "23F79");
    assert_eq!(desktop.edition, "");
    assert_eq!(desktop.variant, OsVariant::Desktop);

    let server = parse_macos_system_version_plist(plist, true);
    assert_eq!(server.id, "darwin");
    assert_eq!(server.pretty_name, "macOS Server 14.5");
    assert_eq!(server.edition, "Server");
    assert_eq!(server.variant, OsVariant::Server);
}

#[test]
fn classifies_windows_desktop_server_and_domain_controller() {
    let win10 = classify_windows_release(10, 0, 19045, 1, 101);
    assert_eq!(win10.id, "windows");
    assert_eq!(win10.name, "Windows 10");
    assert_eq!(win10.version_id, "10");
    assert_eq!(win10.version, "10.0.19045");
    assert_eq!(win10.build, "19045");
    assert_eq!(win10.edition, "Home");
    assert_eq!(win10.pretty_name, "Windows 10 Home");
    assert_eq!(win10.variant, OsVariant::Desktop);

    let win11 = classify_windows_release(10, 0, 22631, 1, 48);
    assert_eq!(win11.name, "Windows 11");
    assert_eq!(win11.version_id, "11");
    assert_eq!(win11.edition, "Pro");
    assert_eq!(win11.pretty_name, "Windows 11 Pro");
    assert_eq!(win11.variant, OsVariant::Desktop);

    let srv2022 = classify_windows_release(10, 0, 20348, 3, 8);
    assert_eq!(srv2022.name, "Windows Server 2022");
    assert_eq!(srv2022.version_id, "2022");
    assert_eq!(srv2022.edition, "Datacenter");
    assert_eq!(srv2022.pretty_name, "Windows Server 2022 Datacenter");
    assert_eq!(srv2022.variant, OsVariant::Server);

    let dc2025 = classify_windows_release(10, 0, 26100, 2, 7);
    assert_eq!(dc2025.name, "Windows Server 2025");
    assert_eq!(dc2025.version_id, "2025");
    assert_eq!(dc2025.edition, "Standard");
    assert_eq!(dc2025.variant, OsVariant::DomainController);
    assert_eq!(dc2025.variant.as_str(), "domain-controller");

    let unknown = classify_windows_release(10, 0, 22631, 99, 0);
    assert_eq!(unknown.variant, OsVariant::Unknown);
    assert_eq!(unknown.pretty_name, "Windows 11");
}

#[test]
fn live_host_release_returns_populated_metadata() {
    let info = release();
    assert_ne!(info.id, "");
    assert_ne!(info.name, "");
    assert_ne!(info.architecture, "");
    assert!(matches!(
        info.variant.as_str(),
        "desktop" | "server" | "domain-controller" | "unknown"
    ));
}

#[test]
fn parses_binary_system_version_plist_and_freebsd_and_windows_merge() {
    let mut dict = BTreeMap::new();
    dict.insert(
        "ProductName".to_owned(),
        PlistValue::String("macOS".to_owned()),
    );
    dict.insert(
        "ProductVersion".to_owned(),
        PlistValue::String("15.2".to_owned()),
    );
    dict.insert(
        "ProductBuildVersion".to_owned(),
        PlistValue::String("24C101".to_owned()),
    );
    let bplist = to_binary(&PlistValue::Dict(dict)).expect("bplist00");
    let mac = parse_macos_system_version_plist_bytes(&bplist, false).expect("parse bplist");
    assert_eq!(mac.id, "darwin");
    assert_eq!(mac.version_id, "15.2");
    assert_eq!(mac.codename, "Sequoia");
    assert_eq!(mac.build, "24C101");

    let fbsd = parse_freebsd_version(
        "14.1-RELEASE-p5",
        Some("#!/bin/sh\nUSERLAND_VERSION=\"14.1-RELEASE-p6\"\n"),
        None,
    );
    assert_eq!(fbsd.id, "freebsd");
    assert_eq!(fbsd.version_id, "14.1");
    assert_eq!(fbsd.build, "14.1-RELEASE-p6");
    assert_eq!(fbsd.kernel_version, "14.1-RELEASE-p5");

    let reg = WindowsRegistryRelease {
        display_version: "24H2".to_owned(),
        ubr: "2605".to_owned(),
        edition_id: "Professional".to_owned(),
        current_build_number: "26100".to_owned(),
        product_name: "Windows 10 Pro".to_owned(),
    };
    let pe = PeVersionInfo {
        machine: 0x8664,
        machine_arch: "amd64",
        subsystem: 2,
        fixed: Some(VsFixedFileInfo {
            file_version_ms: (10 << 16),
            file_version_ls: (26100 << 16) | 2605,
            ..VsFixedFileInfo::default()
        }),
        ..PeVersionInfo::default()
    };
    // Simulate app-compat shimmed RtlGetVersion reporting 6.2.9200 (Windows 8).
    let win = merge_windows_release(Some((6, 2, 9200, 1)), 48, &reg, Some(&pe));
    assert_eq!(win.name, "Windows 11");
    assert_eq!(win.version_id, "11");
    assert_eq!(win.display_version, "24H2");
    assert_eq!(win.build, "26100");
    assert_eq!(win.ubr, "2605");
    assert_eq!(win.edition, "Pro");
    assert_eq!(win.kernel_version, "10.0.26100.2605");
    assert_eq!(win.architecture, "amd64");
}
