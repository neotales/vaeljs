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
    // A printable `vael:<len>:...` description is LEGACY (only the
    // `\x1fvael:v2:` sentinel is length-prefixed): it splits at the
    // LAST colon like every other legacy description.
    let parsed =
        keyring::parse_keyctl_describe(42, "user;1000;1000;3f010000;vael:8:vael-app:alice")
            .expect("parse_keyctl_describe");
    assert_eq!(parsed.id, 42);
    assert_eq!(parsed.key_type, "user");
    assert_eq!(parsed.uid, 1000);
    assert_eq!(parsed.permissions, 0x3f01_0000);
    assert_eq!(parsed.service.as_deref(), Some("vael:8:vael-app"));
    assert_eq!(parsed.account.as_deref(), Some("alice"));

    // Legacy `"{service}:{account}"` descriptions still parse.
    let legacy = keyring::parse_keyctl_describe(43, "user;1000;1000;3f010000;vael-app:alice")
        .expect("parse legacy description");
    assert_eq!(legacy.service.as_deref(), Some("vael-app"));
    assert_eq!(legacy.account.as_deref(), Some("alice"));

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
                    .any(|k| k.description == keyring::encode_key_description(&svc, acct))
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
fn linux_keyring_user_scope_roundtrip_live() {
    if !keyring::is_available() {
        return;
    }
    let svc = format!("vael-test-user-svc-{}", std::process::id());
    let acct = "tester";

    // Seed a same-name Session key (best effort) to prove the
    // User-scope staging flow never disturbs it.
    let session_seeded = matches!(
        keyring::save_secret(keyring::KeyringScope::Session, &svc, acct, b"session-value"),
        Ok(())
    );

    match keyring::save_secret(keyring::KeyringScope::User, &svc, acct, b"user-value") {
        Ok(()) => {
            let fetched = keyring::get_secret_string(keyring::KeyringScope::User, &svc, acct)
                .expect("get_secret_string (user)")
                .expect("user secret present");
            assert_eq!(fetched.as_str(), "user-value");

            if session_seeded {
                let session_fetched =
                    keyring::get_secret_string(keyring::KeyringScope::Session, &svc, acct)
                        .expect("get_secret_string (session after user save)")
                        .expect("session secret still present");
                assert_eq!(session_fetched.as_str(), "session-value");
            }

            assert!(
                keyring::remove_secret(keyring::KeyringScope::User, &svc, acct)
                    .expect("remove_secret (user)")
            );
            assert_eq!(
                keyring::get_secret(keyring::KeyringScope::User, &svc, acct)
                    .expect("get user after remove"),
                None
            );

            if session_seeded {
                let _ = keyring::remove_secret(keyring::KeyringScope::Session, &svc, acct);
            }
        }
        // Gracefully skip if container seccomp/LSM blocks keyctl.
        Err(LinuxError::PermissionDenied(_) | LinuxError::Unavailable(_)) => {
            if session_seeded {
                let _ = keyring::remove_secret(keyring::KeyringScope::Session, &svc, acct);
            }
        }
        Err(err) => panic!("unexpected user keyring error: {err}"),
    }
}

#[test]
fn linux_mounts_reject_nul_in_trailing_fields() {
    // Octal-decoded NUL in an extra trailing field beyond the
    // standard columns is rejected, not ignored.
    let trailing_octal_nul = "1 0 8:1 / /tmp rw - ext4 /dev/sda1 rw extra\\000field\n";
    assert!(matches!(
        mounts::parse_mountinfo(trailing_octal_nul),
        Err(LinuxError::InvalidFormat(_))
    ));
    // A harmless extra trailing field without NUL still parses.
    let trailing_ok = "1 0 8:1 / /tmp rw - ext4 /dev/sda1 rw extra-field\n";
    let entries = mounts::parse_mountinfo(trailing_ok).expect("trailing field without NUL parses");
    assert_eq!(entries.len(), 1);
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

#[test]
fn linux_systemd_unit_name_escapes_and_notify_guard() {
    // systemd-escape output is valid (LINUX-07).
    assert!(systemd::validate_unit_name(r"dev-disk-by\x2duuid-abc.device").is_ok());
    assert!(systemd::validate_unit_name(r"mnt-my\x20disk.mount").is_ok());
    // Malformed escapes stay rejected.
    assert!(systemd::validate_unit_name(r"\x2dfoo.service").is_ok());
    for bad in [r"foo\x2", r"foo\xZZbar", r"foo\", r"foo\x00bar"] {
        assert!(matches!(
            systemd::validate_unit_name(bad),
            Err(LinuxError::InvalidInput(_))
        ));
    }
    // notify() is single-line KEY=VALUE only (LINUX-18); forging a
    // second key via an embedded newline is rejected, while
    // notify_raw remains the explicit multi-line escape hatch (it
    // only fails here on socket grounds, never on validation).
    assert!(matches!(
        systemd::notify("STATUS=a\nREADY=1"),
        Err(LinuxError::InvalidInput(_))
    ));
    assert!(matches!(
        systemd::notify("not a kv line"),
        Err(LinuxError::InvalidInput(_))
    ));
    assert!(systemd::validate_notify_state("READY=1\nSTATUS=Listening").is_ok());
    match systemd::notify_raw("READY=1\nSTATUS=Listening") {
        Ok(_) => {}
        Err(LinuxError::InvalidInput(_)) => panic!("notify_raw must not apply KV validation"),
        Err(_) => {}
    }
    // list caps (LINUX-12).
    let many: String = (0..20_000)
        .map(|i| format!("unit-{i}.service loaded active running test\n"))
        .collect();
    assert_eq!(
        systemd::parse_systemctl_list(&many).len(),
        systemd::MAX_UNIT_ENTRIES
    );
}

// `OsStrExt::from_bytes` is Unix-only; on Windows a NUL-bearing path
// cannot be constructed this way (and the test target must still
// compile for the Windows lanes that run this suite).
#[cfg(unix)]
#[test]
fn linux_mounts_find_mount_rejects_nul() {
    use std::os::unix::ffi::OsStrExt as _;
    let path = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/a\0b"));
    assert!(matches!(
        mounts::find_mount(path),
        Err(LinuxError::InvalidInput(_))
    ));
}

#[test]
fn linux_keyring_payload_caps_precheck() {
    // Kernel "user" key payload cap (32 767) is enforced before any
    // syscall (LINUX-04), on every platform.
    let big = vec![0u8; 40_000];
    assert!(matches!(
        keyring::save_secret(keyring::KeyringScope::Process, "svc", "acct", &big),
        Err(LinuxError::LimitExceeded(_))
    ));
    assert!(matches!(
        keyring::save_secret(keyring::KeyringScope::Process, "svc", "acct", &[]),
        Err(LinuxError::InvalidInput(_))
    ));
}

#[test]
fn linux_keyring_owner_only_permissions_and_unambiguous_encoding() {
    // KEY_POS_ALL | KEY_USR_ALL = 0x3f3f_0000: zero group/other bits.
    assert_eq!(keyring::KEY_PERM_USER_OWNER, 0x3f3f_0000);
    assert_eq!(keyring::KEY_PERM_USER_OWNER & 0x0000_ffff, 0);

    // Length-prefixed descriptions never collide across the boundary.
    let a = keyring::encode_key_description("a:b", "c");
    let b = keyring::encode_key_description("a", "b:c");
    assert_ne!(a, b);
    for (encoded, svc, acct) in [(a, "a:b", "c"), (b, "a", "b:c")] {
        let parsed =
            keyring::parse_keyctl_describe(7, &format!("user;1000;1000;3f3f0000;{encoded}"))
                .expect("parse encoded description");
        assert_eq!(parsed.service.as_deref(), Some(svc));
        assert_eq!(parsed.account.as_deref(), Some(acct));
    }
}

#[test]
fn linux_systemd_show_cap_applies_to_all_properties() {
    let mut text = String::new();
    for i in 0..5000 {
        text.push_str(&format!("Prop{i}=v{i}\n"));
    }
    text.push_str("Id=late.service\nMainPID=77\n");
    let status = systemd::parse_systemctl_show(&text);
    assert_eq!(status.properties.len(), systemd::MAX_SHOW_PROPERTIES);
    // Keys arriving after the cap are ignored CONSISTENTLY: they are
    // neither stored in `properties` nor captured into typed fields,
    // so the two representations can never disagree.
    assert!(!status.properties.contains_key("Id"));
    assert_eq!(status.id, "");
    assert_eq!(status.main_pid, None);
    // A duplicate key arriving after the cap is likewise ignored in
    // both representations (the retained snapshot is frozen).
    let dup = format!("{text}Prop0=updated\n");
    let status = systemd::parse_systemctl_show(&dup);
    assert_eq!(status.properties.len(), systemd::MAX_SHOW_PROPERTIES);
    assert_eq!(
        status.properties.get("Prop0").map(String::as_str),
        Some("v0")
    );
    // A duplicate typed key past the cap does not overwrite the
    // typed field inconsistently with the retained map value.
    let mut text2 = String::from("Id=early.service\n");
    for i in 0..5000 {
        text2.push_str(&format!("Prop{i}=v{i}\n"));
    }
    text2.push_str("Id=late.service\n");
    let status = systemd::parse_systemctl_show(&text2);
    assert_eq!(status.id, "early.service");
    assert_eq!(
        status.properties.get("Id").map(String::as_str),
        Some("early.service")
    );
}

#[test]
fn linux_mounts_reject_nul_and_decode_option_escapes() {
    // Literal NUL byte in a line.
    let literal_nul = "1 0 8:1 / /tmp/a\0b rw - ext4 /dev/sda1 rw\n";
    assert!(matches!(
        mounts::parse_mountinfo(literal_nul),
        Err(LinuxError::InvalidFormat(_))
    ));
    // Octal-decoded `\000` NUL in the mount point.
    let octal_nul = "1 0 8:1 / /tmp/a\\000b rw - ext4 /dev/sda1 rw\n";
    assert!(matches!(
        mounts::parse_mountinfo(octal_nul),
        Err(LinuxError::InvalidFormat(_))
    ));
    // Octal escapes inside mount/super options are decoded.
    let opts = "1 0 8:1 / / rw,foo\\040bar - ext4 /dev/sda1 rw,baz\\011qux\n";
    let entries = mounts::parse_mountinfo(opts).expect("option escapes decode");
    assert_eq!(entries[0].mount_options, vec!["rw", "foo bar"]);
    assert_eq!(entries[0].super_options, vec!["rw", "baz\tqux"]);
}

#[test]
fn linux_libsecret_collection_selector_validation() {
    for ok in [
        "default",
        "session",
        "/org/freedesktop/secrets/collection/login",
        "/org/freedesktop/secrets/collection/a1_B2",
    ] {
        assert!(libsecret::validate_collection_selector(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "login",
        "/org/freedesktop/secrets/collection/",
        "/org/freedesktop/secrets/collection/a/b",
        "/org/freedesktop/secrets/collection/a..b",
        "/org/freedesktop/secrets/collection/a b",
        "/org/freedesktop/secrets/collection/a-b",
        "/org/freedesktop/secrets/collection/\0",
        "/org/freedesktop/secrets/alias/login",
        "default\0",
    ] {
        assert!(
            matches!(
                libsecret::validate_collection_selector(bad),
                Err(LinuxError::InvalidInput(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn linux_libsecret_label_validation() {
    // Labels are display strings (LINUX-17): "" and spaces are fine.
    assert!(libsecret::validate_label("").is_ok());
    assert!(libsecret::validate_label("My Label With Spaces").is_ok());
    assert!(matches!(
        libsecret::validate_label("bad\nlabel"),
        Err(LinuxError::InvalidInput(_))
    ));
}
