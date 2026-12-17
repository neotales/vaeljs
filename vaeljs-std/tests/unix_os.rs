use vaeljs_std::unix::{UnixError, UnixErrorCode, rlimit, signals, user};

#[test]
fn unix_user_and_umask_work() {
    assert_eq!(user::is_available(), cfg!(unix));
    if !user::is_available() {
        assert_eq!(
            user::uid().unwrap_err().code(),
            UnixErrorCode::UnsupportedPlatform
        );
        return;
    }

    let uid = user::uid().expect("uid");
    let euid = user::euid().expect("euid");
    let gid = user::gid().expect("gid");
    let egid = user::egid().expect("egid");
    let _ = (euid, egid);

    let groups = user::groups().expect("groups");
    assert!(groups.len() <= 65_536);

    let pw = user::get_passwd(user::LookupKey::Id(uid))
        .expect("get_passwd by uid")
        .expect("current uid exists");
    assert_eq!(pw.uid, uid);
    assert!(!pw.name.is_empty());

    let pw_by_name = user::get_passwd(user::LookupKey::Name(&pw.name))
        .expect("get_passwd by name")
        .expect("name exists");
    assert_eq!(pw_by_name.uid, uid);

    let grp = user::get_group(user::LookupKey::Id(gid))
        .expect("get_group by gid")
        .expect("current gid exists");
    assert_eq!(grp.gid, gid);

    let grp_by_name = user::get_group(user::LookupKey::Name(&grp.name))
        .expect("get_group by name")
        .expect("group name exists");
    assert_eq!(grp_by_name.gid, gid);

    assert_eq!(
        user::get_passwd(user::LookupKey::Name("__vael_missing_user_12345__")).expect("missing"),
        None
    );
    assert!(matches!(
        user::get_passwd(user::LookupKey::Name("bad\0name")),
        Err(UnixError::InvalidInput(_))
    ));
    assert!(matches!(
        user::get_passwd(user::LookupKey::Name("")),
        Err(UnixError::InvalidInput(_))
    ));

    // Read current umask without mutating it permanently.
    let current_mask = user::umask(None).expect("read umask");
    assert_eq!(current_mask & !0o777, 0);
    let restored = user::umask(Some(current_mask)).expect("restore umask");
    assert_eq!(restored, current_mask);

    assert!(matches!(
        user::umask(Some(0o1000)),
        Err(UnixError::InvalidInput(_))
    ));
}

#[test]
fn unix_signals_table_and_validation() {
    assert_eq!(signals::is_available(), cfg!(unix));
    assert_eq!(signals::Signal::all().len(), 27);
    assert_eq!(
        signals::Signal::from_name("SIGTERM"),
        Some(signals::Signal::SigTerm)
    );
    assert_eq!(
        signals::Signal::from_name("winch"),
        Some(signals::Signal::SigWinch)
    );
    assert_eq!(signals::Signal::SigKill.as_str(), "SIGKILL");

    if signals::is_available() {
        let num = signals::Signal::SigTerm.number().expect("number");
        assert!(num > 0);
        assert_eq!(
            signals::Signal::from_number(num),
            Some(signals::Signal::SigTerm)
        );
    }

    // Reject dangerous broadcast and i32::MIN targets.
    assert!(matches!(
        signals::kill(-1, signals::Signal::SigTerm),
        Err(UnixError::InvalidInput(_))
    ));
    assert!(matches!(
        signals::kill(i32::MIN, signals::Signal::SigTerm),
        Err(UnixError::InvalidInput(_))
    ));
    assert!(matches!(
        signals::kill_with_options(
            i32::MIN,
            signals::Signal::SigTerm,
            signals::KillOptions {
                allow_broadcast: true,
                ..signals::KillOptions::default()
            }
        ),
        Err(UnixError::InvalidInput(_))
    ));

    // Sending a benign signal (SIGCONT or SIGWINCH) to a non-existent pgid returns NotFound.
    if signals::is_available() {
        let res = signals::kill_with_options(
            -999_999_123,
            signals::Signal::SigCont,
            signals::KillOptions {
                allow_process_group: true,
                ..signals::KillOptions::default()
            },
        );
        assert!(matches!(
            res,
            Err(UnixError::NotFound | UnixError::PermissionDenied(_))
        ));
    }
}

#[test]
fn unix_rlimit_get_and_validation() {
    assert_eq!(rlimit::is_available(), cfg!(unix));
    assert_eq!(
        rlimit::Resource::from_name("RLIMIT_NOFILE"),
        Some(rlimit::Resource::NoFile)
    );
    assert_eq!(
        rlimit::Resource::from_name("stack"),
        Some(rlimit::Resource::Stack)
    );

    if !rlimit::is_available() {
        return;
    }

    for res in [
        rlimit::Resource::NoFile,
        rlimit::Resource::NProc,
        rlimit::Resource::As,
        rlimit::Resource::Core,
        rlimit::Resource::Cpu,
        rlimit::Resource::FSize,
        rlimit::Resource::MemLock,
        rlimit::Resource::Stack,
    ] {
        let lim = rlimit::get(res).expect("getrlimit");
        if let (Some(s), Some(h)) = (lim.soft, lim.hard) {
            assert!(s <= h);
        }
    }

    // Re-applying current RLIMIT_NOFILE must succeed cleanly.
    let nofile = rlimit::get(rlimit::Resource::NoFile).expect("nofile");
    rlimit::set(rlimit::Resource::NoFile, nofile.soft, nofile.hard).expect("set same nofile");

    assert!(matches!(
        rlimit::set(rlimit::Resource::NoFile, Some(200), Some(100)),
        Err(UnixError::InvalidInput(_))
    ));
    assert!(matches!(
        rlimit::set(rlimit::Resource::NoFile, None, Some(100)),
        Err(UnixError::InvalidInput(_))
    ));
    assert!(matches!(
        rlimit::set(rlimit::Resource::NoFile, Some(u64::MAX), None),
        Err(UnixError::InvalidInput(_))
    ));
}
