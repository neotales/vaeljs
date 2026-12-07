use std::path::Path;

use vaeljs_std::linux::{LinuxError, LinuxErrorCode, keyring, libsecret, mounts, systemd};

#[test]
fn linux_mounts_parse_and_find() {
    let fixture = "\
22 1 0:21 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw\n\
30 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n\
45 30 0:39 / /var/my\\040dir\\011tab\\134slash rw,nosuid - tmpfs tmpfs rw,size=1024k\n";

    let entries = mounts::parse_mountinfo(fixture).expect("parse_mountinfo");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].mount_point, "/proc");
    assert_eq!(entries[1].fs_type, "ext4");
    assert_eq!(entries[1].source, "/dev/nvme0n1p2");
    assert_eq!(entries[2].mount_point, "/var/my dir\ttab\\slash");

    let found = mounts::find_mount_in(&entries, Path::new("/proc/cpuinfo")).expect("proc mount");
    assert_eq!(found.mount_point, "/proc");

    // Prefix boundary: `/proc2` must match `/`, not `/proc`.
    let root_match = mounts::find_mount_in(&entries, Path::new("/proc2/file")).expect("root mount");
    assert_eq!(root_match.mount_point, "/");

    // Reject empty mount_point so Path::new("") cannot match everything.
    let empty_mp = "22 1 0:21 /  rw - proc proc rw\n";
    assert!(matches!(
        mounts::parse_mountinfo(empty_mp),
        Err(LinuxError::InvalidFormat(_))
    ));

    assert_eq!(mounts::is_available(), cfg!(target_os = "linux"));
    if mounts::is_available() {
        let real = mounts::list().expect("list /proc/self/mountinfo");
        assert!(!real.is_empty());
        let root = mounts::find_mount(Path::new("/")).expect("find_mount(/)");
        assert!(root.is_some());
    }
}

#[test]
fn linux_systemd_parsers_and_validation() {
    let show_text = "\
Id=sshd.service\n\
LoadState=loaded\n\
ActiveState=active\n\
SubState=running\n\
UnitFileState=enabled\n\
Description=OpenSSH Daemon\n\
MainPID=1234\n\
Result=success\n";
    let status = systemd::parse_systemctl_show(show_text);
    assert_eq!(status.id, "sshd.service");
    assert_eq!(status.active_state, "active");
    assert_eq!(status.main_pid, Some(1234));
    assert_eq!(status.unit_file_state.as_deref(), Some("enabled"));

    let list_text = "\
  sshd.service   loaded active running OpenSSH Daemon\n\
  cron.service   loaded active running Regular background program\n";
    let units = systemd::parse_systemctl_list(list_text);
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].unit, "sshd.service");
    assert_eq!(units[0].description, "OpenSSH Daemon");

    assert_eq!(
        systemd::parse_watchdog_usec(Some("5000000"), Some("42"), 42),
        Some(5_000_000)
    );
    assert_eq!(
        systemd::parse_watchdog_usec(Some("5000000"), Some("99"), 42),
        None
    );

    // Strict unit name validation.
    for bad in [
        "",
        "-bad",
        ".hidden",
        "a..b",
        "foo/bar",
        "foo;rm -rf /",
        "a\0b",
    ] {
        assert!(matches!(
            systemd::validate_unit_name(bad),
            Err(LinuxError::InvalidInput(_))
        ));
    }
    assert!(systemd::validate_unit_name("vael-worker@1.service").is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_systemd_sd_notify_unix_datagram_roundtrip() {
    use std::os::unix::net::UnixDatagram;

    let tmp = tempfile::tempdir().expect("tempdir");
    let sock_path = tmp.path().join("notify.sock");
    let server = UnixDatagram::bind(&sock_path).expect("bind UnixDatagram");
    server
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .expect("timeout");

    systemd::notify_with_socket(
        sock_path.to_str().expect("utf8 path"),
        "READY=1\nSTATUS=Serving",
    )
    .expect("notify_with_socket");

    let mut buf = [0u8; 256];
    let n = server.recv(&mut buf).expect("recv");
    assert_eq!(&buf[..n], b"READY=1\nSTATUS=Serving");

    // Also test Linux abstract socket (`@name`).
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::net::SocketAddr;
    let abs_name = format!("vael-test-notify-{}", std::process::id());
    let abs_addr = SocketAddr::from_abstract_name(abs_name.as_bytes()).expect("abstract addr");
    let abs_server = UnixDatagram::bind_addr(&abs_addr).expect("bind abstract");
    abs_server
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .expect("timeout");

    systemd::notify_with_socket(&format!("@{abs_name}"), "WATCHDOG=1")
        .expect("notify abstract socket");
    let n2 = abs_server.recv(&mut buf).expect("recv abstract");
    assert_eq!(&buf[..n2], b"WATCHDOG=1");

    // Reject filesystem paths >= 108 bytes (`sun_path` including trailing NUL).
    let oversized_sock = format!("/{}", "a".repeat(107));
    assert_eq!(oversized_sock.len(), 108);
    assert!(matches!(
        systemd::notify_with_socket(&oversized_sock, "READY=1"),
        Err(LinuxError::InvalidInput(_))
    ));
}

#[test]
fn linux_keyring_describe_parser_and_roundtrip() {
    let parsed = keyring::parse_keyctl_describe(42, "user;1000;1000;3f010000;vael-app:alice")
        .expect("parse_keyctl_describe");
    assert_eq!(parsed.id, 42);
    assert_eq!(parsed.key_type, "user");
    assert_eq!(parsed.uid, 1000);
    assert_eq!(parsed.permissions, 0x3f01_0000);
    assert_eq!(parsed.service.as_deref(), Some("vael-app"));
    assert_eq!(parsed.account.as_deref(), Some("alice"));

    if !keyring::is_available() {
        return;
    }

    let svc = format!("vael-test-svc-{}", std::process::id());
    let acct = "tester";
    match keyring::save_secret(keyring::KeyringScope::Session, &svc, acct, b"s3cr3t-value") {
        Ok(()) => {
            let fetched = keyring::get_secret_string(keyring::KeyringScope::Session, &svc, acct)
                .expect("get_secret_string")
                .expect("secret present");
            assert_eq!(fetched.as_str(), "s3cr3t-value");

            let keys = keyring::list_keys(keyring::KeyringScope::Session).expect("list_keys");
            assert!(
                keys.iter()
                    .any(|k| k.description == format!("{svc}:{acct}"))
            );

            keyring::set_timeout(keyring::KeyringScope::Session, &svc, acct, 60)
                .expect("set_timeout");

            assert!(
                keyring::remove_secret(keyring::KeyringScope::Session, &svc, acct)
                    .expect("remove_secret")
            );
            assert_eq!(
                keyring::get_secret(keyring::KeyringScope::Session, &svc, acct)
                    .expect("get after remove"),
                None
            );
        }
        // Gracefully skip if container seccomp/LSM blocks add_key.
        Err(LinuxError::PermissionDenied(_) | LinuxError::Unavailable(_)) => {}
        Err(err) => panic!("unexpected keyring error: {err}"),
    }
}

#[test]
fn linux_libsecret_headless_safety() {
    let _avail = libsecret::is_available();
    if !libsecret::is_available() {
        let res = libsecret::get_secret("vael-test", "alice");
        assert!(res.is_err());
        let code = res.unwrap_err().code();
        assert!(matches!(
            code,
            LinuxErrorCode::Unavailable | LinuxErrorCode::UnsupportedPlatform
        ));
    }
    assert!(matches!(
        libsecret::get_secret("", "alice"),
        Err(LinuxError::InvalidInput(_))
    ));
    assert!(matches!(
        libsecret::get_secret("svc", "bad\0acct"),
        Err(LinuxError::InvalidInput(_))
    ));
}
