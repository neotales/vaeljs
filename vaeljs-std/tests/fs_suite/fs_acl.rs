use std::collections::HashSet;
use std::fs;
use std::path::Path;

use vaeljs_std::fs::acl::{
    AclEntry, AclError, AclErrorCode, AclPermission, AclPrincipal, AclScheme, EXPORTS,
    MAX_XATTR_SIZE, SPECIFIER, SetAclOptions, capabilities, encode_posix_acl_xattr, get_acl,
    get_mode, get_xattr, list_xattrs, parse_posix_acl_xattr, remove_xattr, set_acl, set_mode,
    set_xattr,
};

#[cfg(unix)]
fn create_symlink(original: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(original, link)
}

#[cfg(windows)]
fn create_symlink(original: &Path, link: &Path) -> std::io::Result<()> {
    if original.is_dir() {
        std::os::windows::fs::symlink_dir(original, link)
    } else {
        std::os::windows::fs::symlink_file(original, link)
    }
}

fn assert_code<T: std::fmt::Debug>(res: Result<T, AclError>, expected: AclErrorCode) -> AclError {
    let err = res.expect_err("expected error");
    assert_eq!(err.code(), expected, "unexpected error: {err}");
    assert!(err.code().as_str().starts_with("VAEL_FS_ACL_"));
    err
}

fn entry(principal: &str, read: bool, write: bool, execute: bool) -> AclEntry {
    AclEntry {
        principal: principal.to_owned(),
        allow: true,
        read,
        write,
        execute,
        raw_mask: None,
    }
}

#[test]
fn acl_module_metadata_and_capabilities_are_accurate() {
    assert_eq!(SPECIFIER, "vael:fs/acl");
    assert_eq!(
        EXPORTS,
        &[
            "capabilities",
            "getMode",
            "setMode",
            "getAcl",
            "setAcl",
            "listXattrs",
            "getXattr",
            "setXattr",
            "removeXattr",
        ]
    );
    let unique: HashSet<&str> = EXPORTS.iter().copied().collect();
    assert_eq!(unique.len(), EXPORTS.len());

    let caps = capabilities();
    assert_eq!(caps.platform, std::env::consts::OS);
    if cfg!(target_os = "linux") {
        assert!(caps.posix_mode);
        assert!(caps.posix_acl);
        assert!(caps.xattr);
        assert!(!caps.windows_dacl);
    } else if cfg!(target_os = "macos") {
        assert!(caps.posix_mode);
        assert!(!caps.posix_acl);
        assert!(caps.xattr);
        assert!(!caps.windows_dacl);
    } else if cfg!(windows) {
        assert!(!caps.posix_mode);
        assert!(!caps.posix_acl);
        assert!(!caps.xattr);
        assert!(caps.windows_dacl);
    }
}

#[test]
fn mode_roundtrip_validation_and_symlink_handling() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mode.txt");
    fs::write(&file, b"acl-mode").unwrap();

    #[cfg(unix)]
    {
        set_mode(&file, 0o640, false).unwrap();
        let info = get_mode(&file, false).unwrap();
        assert_eq!(info.permissions, 0o640);
        assert!(info.owner.is_some());
        assert!(info.group.is_some());
        assert!(!info.readonly);

        set_mode(&file, 0o755, false).unwrap();
        let info = get_mode(&file, false).unwrap();
        assert_eq!(info.permissions, 0o755);

        set_mode(&file, 0o444, false).unwrap();
        assert!(get_mode(&file, false).unwrap().readonly);
    }

    #[cfg(windows)]
    {
        set_mode(&file, 0o444, false).unwrap();
        assert!(get_mode(&file, false).unwrap().readonly);
        set_mode(&file, 0o644, false).unwrap();
        assert!(!get_mode(&file, false).unwrap().readonly);
        assert_code(set_mode(&file, 0o4755, false), AclErrorCode::Unsupported);
    }

    assert_code(
        set_mode(&file, 0o10000, false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(get_mode("", false), AclErrorCode::InvalidArgument);
    assert_code(get_mode("bad\0path", false), AclErrorCode::InvalidArgument);
    assert_code(set_mode("", 0o644, false), AclErrorCode::InvalidArgument);
    assert_code(
        set_mode("bad\0path", 0o644, false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(
        get_mode(dir.path().join("missing"), false),
        AclErrorCode::NotFound,
    );

    let link = dir.path().join("mode-link");
    if create_symlink(&file, &link).is_ok() {
        // `get_mode(&link, false)` inspects the symlink itself cleanly.
        let link_info = get_mode(&link, false).unwrap();
        // `get_mode(&link, true)` follows to the target file.
        let target_info = get_mode(&link, true).unwrap();
        #[cfg(unix)]
        assert_eq!(target_info.permissions, 0o444);
        let _ = (link_info, target_info);

        // `set_mode(&link, ..., false)` refuses symlinks, including with a trailing slash.
        assert_code(set_mode(&link, 0o600, false), AclErrorCode::SymlinkRefused);
        let slash_link = format!("{}/", link.display());
        assert_code(
            set_mode(&slash_link, 0o600, false),
            AclErrorCode::SymlinkRefused,
        );

        let dot_link = link.join(".");
        assert_code(get_mode(&dot_link, false), AclErrorCode::InvalidArgument);
    }
}

#[test]
fn acl_roundtrip_and_platform_error_guards() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("acl.txt");
    fs::write(&file, b"acl-data").unwrap();

    #[cfg(unix)]
    {
        let desired = vec![
            entry("owner", true, true, false),
            entry("group", true, false, false),
            entry("other", false, false, false),
        ];
        set_acl(&file, &desired, SetAclOptions::default()).unwrap();

        let info = get_acl(&file, false).unwrap();
        assert_eq!(info.scheme, AclScheme::Posix);
        assert_eq!(info.mode, Some(0o640));
        assert_eq!(info.entries.len(), 3);
        assert_eq!(info.entries[0].principal, "owner");
        assert!(info.entries[0].read && info.entries[0].write && !info.entries[0].execute);
        assert_eq!(info.entries[1].principal, "group");
        assert!(info.entries[1].read && !info.entries[1].write && !info.entries[1].execute);
        assert_eq!(info.entries[2].principal, "other");
        assert!(!info.entries[2].read && !info.entries[2].write && !info.entries[2].execute);

        // Merge update (`replace: false`) updates only `other` while keeping `owner` and `group`.
        set_acl(
            &file,
            &[entry("other", true, false, true)],
            SetAclOptions {
                replace: false,
                ..Default::default()
            },
        )
        .unwrap();
        let merged = get_acl(&file, false).unwrap();
        assert_eq!(merged.mode, Some(0o645));

        // Deny ACEs are explicitly unsupported on POSIX.
        let deny = vec![AclEntry {
            principal: "owner".to_owned(),
            allow: false,
            read: true,
            write: false,
            execute: false,
            raw_mask: None,
        }];
        assert_code(
            set_acl(&file, &deny, SetAclOptions::default()),
            AclErrorCode::Unsupported,
        );

        // Requesting Windows scheme on Unix is explicitly unsupported.
        assert_code(
            set_acl(
                &file,
                &desired,
                SetAclOptions {
                    scheme: Some(AclScheme::Windows),
                    ..Default::default()
                },
            ),
            AclErrorCode::Unsupported,
        );

        // Invalid principals are rejected.
        assert_code(
            set_acl(
                &file,
                &[entry("not-a-principal", true, false, false)],
                SetAclOptions::default(),
            ),
            AclErrorCode::InvalidArgument,
        );
        assert_code(
            set_acl(
                &file,
                &[entry("user:abc", true, false, false)],
                SetAclOptions::default(),
            ),
            AclErrorCode::InvalidArgument,
        );

        // Extended POSIX ACL round-trip (Linux) or explicit Unsupported if filesystem disables it.
        let uid = get_mode(&file, false).unwrap().owner.unwrap();
        let extended = vec![
            entry("owner", true, true, false),
            entry("group", true, false, false),
            entry("other", false, false, false),
            entry(&format!("user:{uid}"), true, true, true),
        ];
        match set_acl(&file, &extended, SetAclOptions::default()) {
            Ok(()) => {
                let acl = get_acl(&file, false).unwrap();
                assert!(
                    acl.entries
                        .iter()
                        .any(|e| e.principal == format!("user:{uid}"))
                );
                set_acl(&file, &desired, SetAclOptions::default()).unwrap();
                let cleared = get_acl(&file, false).unwrap();
                assert!(
                    !cleared
                        .entries
                        .iter()
                        .any(|e| e.principal.starts_with("user:"))
                );
            }
            Err(err) => {
                assert_eq!(
                    err.code(),
                    AclErrorCode::Unsupported,
                    "unexpected error: {err}"
                );
            }
        }

        if let Some(target_tmp) = option_env!("CARGO_TARGET_TMPDIR") {
            let fs_dir = tempfile::tempdir_in(target_tmp).unwrap();
            let fs_file = fs_dir.path().join("posix-acl.txt");
            fs::write(&fs_file, b"acl").unwrap();
            match set_acl(&fs_file, &extended, SetAclOptions::default()) {
                Ok(()) => {
                    let acl = get_acl(&fs_file, false).unwrap();
                    assert!(
                        acl.entries
                            .iter()
                            .any(|e| e.principal == format!("user:{uid}"))
                    );
                    assert!(acl.entries.iter().any(|e| e.principal == "mask"));
                    set_acl(&fs_file, &desired, SetAclOptions::default()).unwrap();
                    let cleared = get_acl(&fs_file, false).unwrap();
                    assert_eq!(cleared.entries.len(), 3);
                }
                Err(err) => {
                    assert_eq!(err.code(), AclErrorCode::Unsupported);
                }
            }
        }

        // Symlink refusal on `set_acl` when `!follow_symlinks`.
        let link = dir.path().join("acl-link");
        create_symlink(&file, &link).unwrap();
        assert_code(
            set_acl(&link, &desired, SetAclOptions::default()),
            AclErrorCode::SymlinkRefused,
        );
        let link_acl = get_acl(&link, false).unwrap();
        assert_eq!(link_acl.scheme, AclScheme::Posix);
    }

    #[cfg(windows)]
    {
        assert_code(
            set_acl(
                &file,
                &[],
                SetAclOptions {
                    scheme: Some(AclScheme::Posix),
                    ..Default::default()
                },
            ),
            AclErrorCode::Unsupported,
        );
        let info = get_acl(&file, false).unwrap();
        assert_eq!(info.scheme, AclScheme::Windows);
        assert!(!info.entries.is_empty());

        // Round-trip both replace (`PROTECTED_DACL_SECURITY_INFORMATION`) and merge writes.
        set_acl(&file, &info.entries, SetAclOptions::default()).unwrap();
        let after_replace = get_acl(&file, false).unwrap();
        assert_eq!(after_replace.scheme, AclScheme::Windows);
        assert!(!after_replace.entries.is_empty());

        set_acl(
            &file,
            &info.entries,
            SetAclOptions {
                replace: false,
                ..Default::default()
            },
        )
        .unwrap();
        let after_merge = get_acl(&file, false).unwrap();
        assert_eq!(after_merge.scheme, AclScheme::Windows);
        assert!(!after_merge.entries.is_empty());
    }
}

#[test]
fn posix_acl_binary_codec_and_helpers() {
    let perm = AclPermission::from_posix_bits(0o5);
    assert!(perm.read && !perm.write && perm.execute);
    assert_eq!(perm.to_posix_bits(), 0o5);

    assert_eq!(
        AclPrincipal::parse_posix("user:42").unwrap(),
        AclPrincipal::User(42)
    );
    assert_eq!(
        AclPrincipal::parse_posix("group:7").unwrap(),
        AclPrincipal::NamedGroup(7)
    );
    assert_code(
        AclPrincipal::parse_posix("user:"),
        AclErrorCode::InvalidArgument,
    );

    let entries = vec![
        entry("owner", true, true, true),
        entry("group", true, false, false),
        entry("other", false, false, false),
        entry("mask", true, true, false),
        entry("user:1001", true, true, false),
    ];
    let bytes = encode_posix_acl_xattr(&entries).unwrap();
    let parsed = parse_posix_acl_xattr(&bytes).unwrap();
    assert_eq!(parsed.len(), 5);
    assert_eq!(parsed[1].principal, "user:1001");
    assert_eq!(parsed[3].principal, "mask");
    assert_eq!(parsed[3].permissions(), AclPermission::from_posix_bits(0o6));
}

#[test]
fn xattr_validation_symlink_refusal_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("xattr.txt");
    fs::write(&file, b"xattr-data").unwrap();

    // Input validation runs unconditionally on every platform.
    assert_code(list_xattrs("", false), AclErrorCode::InvalidArgument);
    assert_code(
        list_xattrs("bad\0path", false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(get_xattr(&file, "", false), AclErrorCode::InvalidArgument);
    assert_code(
        get_xattr(&file, "bad\0name", false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(
        set_xattr(&file, "", b"v", false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(
        set_xattr(&file, "bad\0name", b"v", false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(
        remove_xattr(&file, "", false),
        AclErrorCode::InvalidArgument,
    );
    assert_code(
        remove_xattr(&file, "bad\0name", false),
        AclErrorCode::InvalidArgument,
    );

    let oversized = vec![b'a'; MAX_XATTR_SIZE + 1];
    assert_code(
        set_xattr(&file, "user.oversized", &oversized, false),
        AclErrorCode::LimitExceeded,
    );

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        // Symlink refusal is unconditional even if filesystem disables user.* xattrs.
        let link = dir.path().join("xattr-link");
        create_symlink(&file, &link).unwrap();
        assert_code(
            set_xattr(&link, "user.vael_test", b"val", false),
            AclErrorCode::SymlinkRefused,
        );
        assert_code(
            remove_xattr(&link, "user.vael_test", false),
            AclErrorCode::SymlinkRefused,
        );

        let assert_xattr_roundtrip = |target_file: &Path, allow_unsupported: bool| {
            let attr_name = "user.vaeljs_fs_acl_test";
            match set_xattr(target_file, attr_name, b"hello-xattr", false) {
                Ok(()) => {
                    let names = list_xattrs(target_file, false).unwrap();
                    assert!(names.iter().any(|n| n == attr_name));

                    let val = get_xattr(target_file, attr_name, false).unwrap();
                    assert_eq!(val.as_deref(), Some(b"hello-xattr".as_slice()));

                    // Empty value round-trip.
                    set_xattr(target_file, attr_name, b"", false).unwrap();
                    assert_eq!(
                        get_xattr(target_file, attr_name, false).unwrap(),
                        Some(Vec::new())
                    );

                    remove_xattr(target_file, attr_name, false).unwrap();
                    assert_eq!(get_xattr(target_file, attr_name, false).unwrap(), None);
                    assert_code(
                        remove_xattr(target_file, attr_name, false),
                        AclErrorCode::NotFound,
                    );
                }
                Err(err) => {
                    assert!(
                        allow_unsupported && err.code() == AclErrorCode::Unsupported,
                        "unexpected error: {err}"
                    );
                }
            }
        };

        assert_xattr_roundtrip(&file, true);

        if let Some(target_tmp) = option_env!("CARGO_TARGET_TMPDIR") {
            let fs_dir = tempfile::tempdir_in(target_tmp).unwrap();
            let fs_file = fs_dir.path().join("xattr-fs.txt");
            fs::write(&fs_file, b"xattr-fs-data").unwrap();
            assert_xattr_roundtrip(&fs_file, true);
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        assert_code(list_xattrs(&file, false), AclErrorCode::Unsupported);
        assert_code(
            get_xattr(&file, "user.test", false),
            AclErrorCode::Unsupported,
        );
        assert_code(
            set_xattr(&file, "user.test", b"v", false),
            AclErrorCode::Unsupported,
        );
        assert_code(
            remove_xattr(&file, "user.test", false),
            AclErrorCode::Unsupported,
        );
    }
}

#[test]
fn acl_error_messages_do_not_echo_caller_paths() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("super_secret_acl_path_token");

    let err = get_mode(&secret, false).unwrap_err();
    assert!(!err.to_string().contains("super_secret_acl_path_token"));

    let err = set_mode(&secret, 0o644, false).unwrap_err();
    assert!(!err.to_string().contains("super_secret_acl_path_token"));

    let err = get_xattr(&secret, "user.secret_attr_token", false).unwrap_err();
    assert!(!err.to_string().contains("super_secret_acl_path_token"));
    assert!(!err.to_string().contains("secret_attr_token"));
}
