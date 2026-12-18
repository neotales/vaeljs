use std::path::{Path, PathBuf};

use vaeljs_std::win32::{Win32Error, accounts, cred, env, registry, scheduler, service, shortcut};

#[test]
fn registry_multi_sz_rejects_empty_elements() {
    // REG_MULTI_SZ terminates its list with an empty string, so an
    // empty element cannot be represented and must be rejected.
    assert!(registry::validate_multi_sz_items(&[]).is_ok());
    assert!(registry::validate_multi_sz_items(&["a".into(), "b".into()]).is_ok());
    assert!(matches!(
        registry::validate_multi_sz_items(&["a".into(), "".into()]),
        Err(Win32Error::InvalidArgument(_))
    ));
    assert!(matches!(
        registry::validate_multi_sz_items(&["".into()]),
        Err(Win32Error::InvalidArgument(_))
    ));
    assert_eq!(registry::MAX_ENUM_NAME_BYTES, 4 * 1024 * 1024);
}
#[cfg(not(target_os = "windows"))]
use zeroize::Zeroizing;

#[test]
fn cred_validation_and_target_naming() {
    assert_eq!(cred::is_available(), cfg!(target_os = "windows"));

    let t1 = cred::format_target_name(Some("vael-cli"), Some("alice@example.com"), None)
        .expect("format service/account");
    assert_eq!(t1, "vael-cli/alice@example.com");
    assert_eq!(
        cred::split_target_name(&t1),
        (Some("vael-cli".into()), Some("alice@example.com".into()))
    );

    let t2 = cred::format_target_name(Some("ignored"), Some("ignored"), Some("custom:target"))
        .expect("explicit target_name");
    assert_eq!(t2, "custom:target");
    assert_eq!(cred::split_target_name(&t2), (None, None));

    assert!(matches!(
        cred::format_target_name(Some("bad/svc"), Some("user"), None),
        Err(Win32Error::InvalidArgument(_))
    ));
    assert!(matches!(
        cred::format_target_name(Some("svc*"), Some("user"), None),
        Err(Win32Error::InvalidArgument(_))
    ));
    assert!(matches!(
        cred::format_target_name(None, None, Some("bad\0target")),
        Err(Win32Error::InvalidArgument(_))
    ));

    let too_long = "a".repeat(cred::MAX_TARGET_NAME_UNITS + 1);
    assert!(matches!(
        cred::format_target_name(None, None, Some(&too_long)),
        Err(Win32Error::InvalidArgument(_))
    ));

    assert_eq!(
        cred::format_service_filter(Some("vael-app")).expect("filter"),
        Some("vael-app/*".to_owned())
    );
    assert!(cred::format_service_filter(Some("vael/*")).is_err());

    let decoded = cred::decode_secret_utf8(b"s3cr3t-token").expect("utf8");
    assert_eq!(decoded.as_str(), "s3cr3t-token");
    assert!(cred::decode_secret_utf8(&[0xFF, 0xFE]).is_err());

    #[cfg(not(target_os = "windows"))]
    {
        let query = cred::CredQuery {
            service: Some("vael".into()),
            account: Some("dev".into()),
            target_name: None,
        };
        let err = cred::get_secret(&query).unwrap_err();
        assert_eq!(err.code_str(), "VAEL_UNSUPPORTED_PLATFORM");
        assert_eq!(
            cred::list_secrets(None).unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
    }
}

#[test]
fn registry_path_parser_and_enums() {
    assert_eq!(registry::is_available(), cfg!(target_os = "windows"));

    let p1 = registry::parse_registry_path(r"HKLM\Software\Vael\Runtime\").expect("parse");
    assert_eq!(p1.root, registry::RootKey::Hklm);
    assert_eq!(p1.subkey, r"Software\Vael\Runtime");

    let p2 = registry::parse_registry_path(r"hkey_current_user\Environment").expect("parse long");
    assert_eq!(p2.root, registry::RootKey::Hkcu);
    assert_eq!(p2.subkey, "Environment");

    let p3 = registry::parse_registry_path("HKCR").expect("root only");
    assert_eq!(p3.root, registry::RootKey::Hkcr);
    assert_eq!(p3.subkey, "");

    assert!(registry::parse_registry_path("").is_err());
    assert!(registry::parse_registry_path(r"HKLM\Bad\\Path").is_err());
    assert!(registry::parse_registry_path(r"HKXX\Foo").is_err());
    assert!(registry::parse_registry_path("HKCU\\bad\0key").is_err());

    assert_eq!(registry::Rights::Read.to_sam(), 0x0002_0019);
    assert_eq!(registry::Wow64View::View64.sam_flag(), 0x0100);
    assert_eq!(registry::Wow64View::View32.sam_flag(), 0x0200);
    assert_eq!(
        registry::RegValue::Dword(42).reg_type(),
        registry::RegType::Dword
    );

    #[cfg(not(target_os = "windows"))]
    {
        let err = registry::get_value(
            registry::RootKey::Hkcu,
            "Environment",
            Some("Path"),
            registry::Wow64View::Default,
        )
        .unwrap_err();
        assert_eq!(err.code_str(), "VAEL_UNSUPPORTED_PLATFORM");
    }
}

#[test]
fn env_path_merge_and_expand_detection() {
    assert_eq!(env::is_available(), cfg!(target_os = "windows"));

    assert!(env::should_use_expand_sz("Path", r"C:\Windows\System32"));
    assert!(env::should_use_expand_sz("PATH", r"C:\bin"));
    assert!(env::should_use_expand_sz(
        "VAEL_HOME",
        r"%USERPROFILE%\.vael"
    ));
    assert!(!env::should_use_expand_sz("VAEL_HOME", r"C:\vael"));
    assert!(!env::should_use_expand_sz("PCT", "100% done"));
    assert!(!env::should_use_expand_sz("PCT", "100%%"));

    assert!(env::validate_env_name("FOO").is_ok());
    assert!(env::validate_env_name("").is_err());
    assert!(env::validate_env_name("FOO=BAR").is_err());
    assert!(env::validate_env_value("val\0ue").is_err());

    let (joined, items) =
        env::merge_path_append(r"C:\Tools;C:\Bin;c:\tools", r"C:\Vael\bin").expect("append");
    assert_eq!(items, vec![r"C:\Tools", r"C:\Bin", r"C:\Vael\bin"]);
    assert_eq!(joined, r"C:\Tools;C:\Bin;C:\Vael\bin");

    let (_, deduped) =
        env::merge_path_append(r"C:\Tools;C:\Bin", r"c:\tools").expect("append existing ci");
    assert_eq!(deduped, vec![r"C:\Tools", r"C:\Bin"]);

    let (_, prepended) =
        env::merge_path_prepend(r"C:\Tools;C:\Vael\bin;C:\Bin", r"c:\vael\bin").expect("prepend");
    assert_eq!(prepended, vec![r"c:\vael\bin", r"C:\Tools", r"C:\Bin"]);

    let (_, removed) =
        env::merge_path_remove(r"C:\Tools;C:\Vael\bin;C:\Bin", r"C:\VAEL\BIN").expect("remove");
    assert_eq!(removed, vec![r"C:\Tools", r"C:\Bin"]);

    assert!(env::merge_path_append("C:\\Bin", "bad;entry").is_err());

    #[cfg(not(target_os = "windows"))]
    {
        assert_eq!(
            env::get(env::EnvScope::User, "Path")
                .unwrap_err()
                .code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
        assert_eq!(
            env::broadcast_change(1000).unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
    }
}

#[test]
fn accounts_name_validation_and_platform_guard() {
    assert_eq!(accounts::is_available(), cfg!(target_os = "windows"));

    assert!(accounts::validate_account_name("vael_svc").is_ok());
    assert!(accounts::validate_account_name("").is_err());
    assert!(accounts::validate_account_name(".").is_err());
    assert!(accounts::validate_account_name("..").is_err());
    assert!(accounts::validate_account_name(" alice").is_err());
    assert!(accounts::validate_account_name("bad/name").is_err());
    assert!(accounts::validate_account_name("bad:name").is_err());
    assert!(accounts::validate_account_name("bad\0name").is_err());

    assert!(accounts::validate_member_name("Alice").is_ok());
    assert!(accounts::validate_member_name(r"BUILTIN\Alice").is_ok());
    assert!(accounts::validate_member_name(r"BUILTIN\").is_err());
    assert!(accounts::validate_member_name(r"A\B\C").is_err());

    #[cfg(not(target_os = "windows"))]
    {
        assert_eq!(
            accounts::list_users().unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
        let opts = accounts::CreateUserOptions {
            name: "vael_test".into(),
            password: Zeroizing::new("P@ssw0rd!".into()),
            full_name: None,
            comment: None,
            home_dir: None,
            disabled: true,
            dont_expire_password: false,
        };
        assert_eq!(
            accounts::create_user(&opts).unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
    }
}

#[test]
fn shortcut_validation_and_platform_guard() {
    assert_eq!(shortcut::is_available(), cfg!(target_os = "windows"));

    assert!(shortcut::validate_lnk_path(Path::new(r"C:\Users\Public\App.LNK")).is_ok());
    assert!(shortcut::validate_lnk_path(Path::new(r"C:\Users\Public\App.exe")).is_err());
    assert!(shortcut::validate_lnk_path(Path::new("")).is_err());

    let opts = shortcut::CreateShortcutOptions {
        lnk_path: PathBuf::from("app.lnk"),
        target: r"C:\Program Files\Vael\vjs.exe".into(),
        arguments: Some("--version".into()),
        working_dir: Some(r"C:\Program Files\Vael".into()),
        description: Some("VaelJS Runtime".into()),
        icon_location: None,
        icon_index: 0,
        hotkey: 0,
        show_cmd: shortcut::ShortcutShowCmd::Normal,
    };
    assert!(shortcut::validate_create_options(&opts).is_ok());

    let mut bad_opts = opts.clone();
    bad_opts.arguments = Some("bad\0arg".into());
    assert!(shortcut::validate_create_options(&bad_opts).is_err());

    #[cfg(not(target_os = "windows"))]
    {
        assert_eq!(
            shortcut::create(&opts).unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
        assert_eq!(
            shortcut::read(Path::new("app.lnk")).unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
    }
}

#[test]
fn service_validation_and_state_mapping() {
    assert_eq!(service::is_available(), cfg!(target_os = "windows"));

    assert!(service::validate_service_name("WinRM").is_ok());
    assert!(service::validate_service_name("").is_err());
    assert!(service::validate_service_name("bad/svc").is_err());
    assert!(service::validate_service_name(r"bad\svc").is_err());
    assert!(service::validate_service_name(" svc").is_err());

    assert_eq!(
        service::ServiceState::from_win32(4),
        service::ServiceState::Running
    );
    assert_eq!(service::ServiceState::from_win32(1).as_str(), "stopped");
    assert_eq!(
        service::ServiceStartType::from_win32(2),
        service::ServiceStartType::Auto
    );
    assert_eq!(service::ServiceStartType::Demand.to_win32(), 3);

    #[cfg(not(target_os = "windows"))]
    {
        assert_eq!(
            service::list().unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
        assert_eq!(
            service::status("WinRM").unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
    }
}

#[test]
fn scheduler_validation_xml_roundtrip_and_csv_parser() {
    assert_eq!(scheduler::is_available(), cfg!(target_os = "windows"));

    assert_eq!(
        scheduler::validate_task_name("Vael/NightlySync").expect("normalize"),
        r"\Vael\NightlySync"
    );
    assert_eq!(
        scheduler::validate_task_name(r"\MyTask").expect("keep leading slash"),
        r"\MyTask"
    );
    assert!(scheduler::validate_task_name("").is_err());
    assert!(scheduler::validate_task_name(r"Vael\..\Escape").is_err());
    assert!(scheduler::validate_task_name("-Create").is_err());
    assert!(scheduler::validate_task_name("/Delete").is_err());
    assert!(scheduler::validate_task_name(r"Vael\Bad:Task").is_err());

    let opts = scheduler::RegisterTaskOptions {
        name: r"\Vael\Sync".into(),
        command: r"C:\Program Files\Vael\vjs.exe".into(),
        arguments: Some(r#"run "C:\scripts\sync.ts" --tag=a&b"#.into()),
        working_dir: Some(r"C:\scripts".into()),
        description: Some("Sync <nightly> & verify".into()),
        author: Some("VaelOps".into()),
        user_id: Some("SYSTEM".into()),
        run_level_highest: true,
        enabled: true,
        trigger: scheduler::TaskTrigger::Daily {
            start_boundary: "2026-01-15T03:00:00".into(),
            interval_days: 1,
        },
    };
    let xml = scheduler::build_task_xml(&opts).expect("build xml");
    assert!(xml.contains("&lt;nightly&gt; &amp; verify"));
    assert!(xml.contains("<DaysInterval>1</DaysInterval>"));

    let parsed = scheduler::parse_task_xml(r"\Vael\Sync", &xml).expect("parse xml");
    assert_eq!(parsed.name, r"\Vael\Sync");
    assert_eq!(
        parsed.command.as_deref(),
        Some(r"C:\Program Files\Vael\vjs.exe")
    );
    assert_eq!(
        parsed.arguments.as_deref(),
        Some(r#"run "C:\scripts\sync.ts" --tag=a&b"#)
    );
    assert_eq!(parsed.working_dir.as_deref(), Some(r"C:\scripts"));
    assert_eq!(
        parsed.description.as_deref(),
        Some("Sync <nightly> & verify")
    );
    assert_eq!(parsed.author.as_deref(), Some("VaelOps"));
    assert_eq!(parsed.user_id.as_deref(), Some("SYSTEM"));
    assert!(parsed.enabled);
    assert!(parsed.run_level_highest);

    let csv = "\"TaskName\",\"Next Run Time\",\"Status\"\n\"\\Vael\\Sync\",\"2026-01-15 03:00:00\",\"Ready\"\n\"\\Other\",\"N/A\",\"Disabled\"\n";
    let listed = scheduler::parse_schtasks_csv(csv);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].name, r"\Vael\Sync");
    assert_eq!(listed[0].status.as_deref(), Some("Ready"));
    assert_eq!(listed[1].status.as_deref(), Some("Disabled"));

    #[cfg(not(target_os = "windows"))]
    {
        assert_eq!(
            scheduler::list().unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
        assert_eq!(
            scheduler::register(&opts, true).unwrap_err().code_str(),
            "VAEL_UNSUPPORTED_PLATFORM"
        );
    }
}
