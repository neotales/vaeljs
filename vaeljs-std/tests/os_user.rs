use vaeljs_std::os::{
    LookupKey, UserError, current_user, is_elevated, lookup_group, lookup_user, user_groups,
};

#[test]
fn current_user_and_groups_and_elevation_work() {
    let cur = current_user().expect("current_user");
    assert!(!cur.username.is_empty());

    let by_name = lookup_user(LookupKey::Name(&cur.username))
        .expect("lookup by name")
        .expect("current user exists");
    assert_eq!(by_name.username, cur.username);

    #[cfg(unix)]
    {
        let uid = cur.uid.expect("unix uid");
        let by_uid = lookup_user(LookupKey::Id(uid))
            .expect("lookup by uid")
            .expect("uid exists");
        assert_eq!(by_uid.uid, Some(uid));

        let gid = cur.gid.expect("unix gid");
        let grp = lookup_group(LookupKey::Id(gid))
            .expect("lookup group by gid")
            .expect("gid exists");
        assert_eq!(grp.gid, Some(gid));

        let grp_by_name = lookup_group(LookupKey::Name(&grp.name))
            .expect("lookup group by name")
            .expect("group name exists");
        assert_eq!(grp_by_name.gid, Some(gid));
    }

    #[cfg(target_os = "windows")]
    {
        let sid = cur.sid.as_deref().expect("windows sid");
        let by_sid = lookup_user(LookupKey::Name(sid))
            .expect("lookup by sid")
            .expect("sid exists");
        assert_eq!(by_sid.sid.as_deref(), Some(sid));

        assert!(
            lookup_user(LookupKey::Name("S-1-5-18"))
                .expect("lookup SYSTEM user")
                .is_none()
        );
        assert!(
            lookup_group(LookupKey::Name("S-1-5-18"))
                .expect("lookup SYSTEM group")
                .is_some()
        );
        assert!(
            lookup_group(LookupKey::Name("S-1-5-32-544"))
                .expect("lookup Administrators")
                .is_some()
        );
        assert!(
            lookup_user(LookupKey::Name("S-1-5-32-544"))
                .expect("lookup Administrators user")
                .is_none()
        );
    }

    let current_groups = user_groups(None).expect("current groups");
    assert!(!current_groups.is_empty());

    let named_groups = user_groups(Some(&cur.username)).expect("named user groups");
    assert!(!named_groups.is_empty());

    let _elevated = is_elevated().expect("is_elevated");
}

#[test]
fn unknown_and_invalid_queries_behave_safely() {
    assert_eq!(
        lookup_user(LookupKey::Name("__vael_nonexistent_user_987654__")).expect("missing user"),
        None
    );
    assert_eq!(
        lookup_group(LookupKey::Name("__vael_nonexistent_group_987654__")).expect("missing group"),
        None
    );
    assert!(
        user_groups(Some("__vael_nonexistent_user_987654__"))
            .expect("missing user groups")
            .is_empty()
    );
    assert!(matches!(
        lookup_user(LookupKey::Name("bad\0user")),
        Err(UserError::InvalidInput(_))
    ));
    assert!(matches!(
        lookup_group(LookupKey::Name("bad\0group")),
        Err(UserError::InvalidInput(_))
    ));
    assert!(matches!(
        user_groups(Some("bad\0user")),
        Err(UserError::InvalidInput(_))
    ));
}
