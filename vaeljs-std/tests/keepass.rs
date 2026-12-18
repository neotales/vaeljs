//! Crate-level tests for the engine-neutral `vael:keepass` core.
//!
//! These tests generate every vault through the API. No committed `.kdbx`
//! fixture is required.

use std::io::Cursor;

use vaeljs_std::keepass::{
    CredentialInput, DeleteMode, DeleteOptions, EntryInput, EntryPatch, GroupInput,
    KeePassErrorCode, KeePassLimits, KeePassLimitsProfile, Limits, ListOptions,
    MergeStrategyOption, PathComparison, SaveOptions, SaveOverrides, SavePreset, SecretInput,
    TotpParams, Vault, build_credentials, parse_uuid, random_uuid, totp, verify_totp,
};

const PASSWORD: &str = "correct horse battery staple";
const CANARY: &str = "s3cret-canary-value";

fn credentials() -> neotales_keepass::KdbxCredentials {
    build_credentials(&CredentialInput {
        password: Some(PASSWORD.to_owned()),
        key_file: None,
        key_file_path: None,
    })
    .expect("credentials")
}

fn recommended() -> SaveOptions {
    SaveOptions {
        preset: SavePreset::Recommended,
        overrides: SaveOverrides::default(),
    }
}

fn create_vault() -> Vault {
    Vault::create(Limits::standard(), Some("vault".to_owned()), None).expect("create")
}

fn open(bytes: &[u8], limits: Limits) -> Result<Vault, vaeljs_std::keepass::KeePassError> {
    let mut creds = credentials();
    Vault::open(bytes, &mut creds, limits)
}

fn roundtrip(vault: &mut Vault) -> Vault {
    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    open(&bytes, Limits::standard()).expect("open")
}

#[test]
fn specifier_is_canonical() {
    assert_eq!(vaeljs_std::keepass::SPECIFIER, "vael:keepass");
    assert_eq!(
        vaeljs_std::keepass::EXPORTS,
        &[
            "KeePassError",
            "create",
            "open",
            "openSync",
            "openFile",
            "openFileSync",
            "parseOtpUri",
            "totp",
            "hotp",
            "verifyTotp",
            "verifyHotp",
            "Database"
        ]
    );
}

#[test]
fn round_trips_a_password_and_reveals_it() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "mail".to_owned(),
                username: Some("alice".to_owned()),
                password: Some(CANARY.to_owned()),
                notes: Some("private".to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    assert_eq!(entry.password.length, CANARY.len());
    assert_eq!(vault.reveal_password(&entry.uuid).expect("reveal"), CANARY);
    let reopened = roundtrip(&mut vault);
    assert_eq!(
        reopened.reveal_password(&entry.uuid).expect("reveal"),
        CANARY
    );
}

#[test]
fn wrong_password_is_auth_without_the_canary() {
    let mut vault = create_vault();
    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let mut wrong = build_credentials(&CredentialInput {
        password: Some("wrong-password".to_owned()),
        key_file: None,
        key_file_path: None,
    })
    .expect("credentials");
    let error = Vault::open(&bytes, &mut wrong, Limits::standard()).expect_err("wrong password");
    assert_eq!(error.code(), KeePassErrorCode::Auth);
    assert_eq!(error.message(), "KDBX authentication failed");
    assert!(!error.message().contains(CANARY));
    assert!(!format!("{:?}", vault.db).contains(CANARY));
}

#[test]
fn key_file_only_and_password_plus_key_file_round_trip() {
    let key = vec![7u8; 32];
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "keyed".to_owned(),
                password: Some(CANARY.to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let mut creds = build_credentials(&CredentialInput {
        password: None,
        key_file: Some(zeroize::Zeroizing::new(key.clone())),
        key_file_path: None,
    })
    .expect("key credentials");
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let mut reopen = build_credentials(&CredentialInput {
        password: None,
        key_file: Some(zeroize::Zeroizing::new(key.clone())),
        key_file_path: None,
    })
    .expect("key credentials");
    let reopened = Vault::open(&bytes, &mut reopen, Limits::standard()).expect("open");
    assert_eq!(
        reopened.reveal_password(&entry.uuid).expect("reveal"),
        CANARY
    );

    let mut both = build_credentials(&CredentialInput {
        password: Some(PASSWORD.to_owned()),
        key_file: Some(zeroize::Zeroizing::new(
            b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_vec(),
        )),
        key_file_path: None,
    })
    .expect("both credentials");
    let bytes = vault.save(&mut both, &recommended()).expect("save");
    let mut reopen = build_credentials(&CredentialInput {
        password: Some(PASSWORD.to_owned()),
        key_file: Some(zeroize::Zeroizing::new(
            b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_vec(),
        )),
        key_file_path: None,
    })
    .expect("both credentials");
    Vault::open(&bytes, &mut reopen, Limits::standard()).expect("open");
}

#[test]
fn rejected_key_file_forms() {
    let empty = build_credentials(&CredentialInput {
        password: None,
        key_file: Some(zeroize::Zeroizing::new(Vec::new())),
        key_file_path: None,
    })
    .expect_err("empty key file");
    assert_eq!(empty.code(), KeePassErrorCode::Invalid);
    let oversized = build_credentials(&CredentialInput {
        password: None,
        key_file: Some(zeroize::Zeroizing::new(vec![0u8; 64 * 1024 + 1])),
        key_file_path: None,
    })
    .expect_err("oversized key file");
    assert_eq!(oversized.code(), KeePassErrorCode::Limit);
    let missing = build_credentials(&CredentialInput::default()).expect_err("missing credentials");
    assert_eq!(missing.code(), KeePassErrorCode::Invalid);
    let empty_password = build_credentials(&CredentialInput {
        password: Some(String::new()),
        key_file: None,
        key_file_path: None,
    })
    .expect_err("empty password");
    assert_eq!(empty_password.code(), KeePassErrorCode::Invalid);
}

#[test]
fn empty_entry_password_is_allowed() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "empty".to_owned(),
                password: Some(String::new()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    assert_eq!(vault.reveal_password(&entry.uuid).expect("reveal"), "");
}

#[test]
fn limits_may_only_lower_the_profile() {
    let too_high = KeePassLimits {
        max_argon2_memory_kib: Some(262_145),
        ..KeePassLimits::default()
    };
    let error = Limits::standard()
        .apply(&too_high)
        .expect_err("raising a limit");
    assert_eq!(error.code(), KeePassErrorCode::Invalid);
    let zero = KeePassLimits {
        max_input_bytes: Some(0),
        ..KeePassLimits::default()
    };
    assert_eq!(
        Limits::standard().apply(&zero).expect_err("zero").code(),
        KeePassErrorCode::Invalid
    );
    let lowered = KeePassLimits {
        max_input_bytes: Some(1024),
        max_entries: Some(10),
        ..KeePassLimits::default()
    };
    let limits = Limits::standard().apply(&lowered).expect("lowered");
    assert_eq!(limits.read.max_input_bytes, 1024);
    assert_eq!(limits.max_entries, 10);
    assert!(KeePassLimitsProfile::parse("trusted").is_some());
    assert!(KeePassLimitsProfile::parse("bogus").is_none());
}

#[test]
fn entry_count_limit_is_enforced_after_parse() {
    let mut vault = create_vault();
    let root = vault.root_group();
    for index in 0..3 {
        vault
            .create_entry(
                &root.uuid,
                &EntryInput {
                    title: format!("entry-{index}"),
                    ..EntryInput::default()
                },
            )
            .expect("entry");
    }
    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let limits = Limits::standard()
        .apply(&KeePassLimits {
            max_entries: Some(3),
            ..KeePassLimits::default()
        })
        .expect("limits");
    let error = open(&bytes, limits).expect_err("entry cap");
    assert_eq!(error.code(), KeePassErrorCode::Limit);
}

#[test]
fn standard_profile_rejects_an_oversized_argon2_header() {
    let mut vault = create_vault();
    let mut creds = credentials();
    let options = SaveOptions {
        preset: SavePreset::Recommended,
        overrides: SaveOverrides {
            argon2_memory_kib: Some(262_145),
            ..SaveOverrides::default()
        },
    };
    let error = vault.save(&mut creds, &options).expect_err("argon2 cap");
    assert!(matches!(
        error.code(),
        KeePassErrorCode::Invalid | KeePassErrorCode::Limit
    ));
    if let Some(detail) = error.limit() {
        assert_eq!(detail.parameter.as_str(), "argon2Memory");
    }
}

#[test]
fn new_database_saves_argon2id_and_opened_writer_settings_are_preserved() {
    let mut vault = create_vault();
    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let reopened = open(&bytes, Limits::standard()).expect("open");
    let meta = reopened.meta();
    assert_eq!(meta.loaded_kdf, Some("argon2id"));
    assert_eq!(meta.loaded_cipher, Some("aes"));
    assert_eq!(meta.loaded_compression, Some("gzip"));

    let mut compatible = create_vault();
    let mut creds = credentials();
    let options = SaveOptions {
        preset: SavePreset::Compatible,
        overrides: SaveOverrides::default(),
    };
    let bytes = compatible.save(&mut creds, &options).expect("save");
    let mut reopened = open(&bytes, Limits::standard()).expect("open");
    assert_eq!(reopened.meta().loaded_kdf, Some("aes"));
    let mut creds = credentials();
    let bytes = reopened
        .save(
            &mut creds,
            &SaveOptions {
                preset: SavePreset::Preserve,
                overrides: SaveOverrides::default(),
            },
        )
        .expect("save");
    assert_eq!(
        open(&bytes, Limits::standard())
            .expect("open")
            .meta()
            .loaded_kdf,
        Some("aes")
    );
    let mut creds = credentials();
    let bytes = reopened.save(&mut creds, &recommended()).expect("save");
    assert_eq!(
        open(&bytes, Limits::standard())
            .expect("open")
            .meta()
            .loaded_kdf,
        Some("argon2id")
    );
}

#[test]
fn lossy_document_refuses_to_save() {
    let mut vault = create_vault();
    // neotales-keepass 0.1 encapsulates the lossless flag; zeroizing the
    // document is the public way to reach the same non-lossless state.
    vault.zeroize();
    let mut creds = credentials();
    let error = vault.save(&mut creds, &recommended()).expect_err("lossy");
    assert_eq!(error.code(), KeePassErrorCode::Lossy);
}

#[test]
fn groups_entries_fields_and_history() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let work = vault
        .create_group(
            &root.uuid,
            &GroupInput {
                name: "Work".to_owned(),
                notes: Some("group notes".to_owned()),
                tags: Some(vec!["team".to_owned()]),
                icon_id: Some(48),
            },
        )
        .expect("group");
    assert_eq!(work.path, "Work");
    let entry = vault
        .create_entry(
            &work.uuid,
            &EntryInput {
                title: "mail".to_owned(),
                username: Some("alice".to_owned()),
                password: Some(CANARY.to_owned()),
                fields: vec![vaeljs_std::keepass::FieldInput {
                    key: "pin".to_owned(),
                    value: "1234".to_owned(),
                    protected: true,
                }],
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let snapshot = vault
        .find_by_uuid(&entry.uuid)
        .expect("find")
        .expect("present");
    let vaeljs_std::keepass::FindResult::Entry(snapshot) = snapshot else {
        panic!("expected entry");
    };
    assert_eq!(snapshot.username.as_deref(), Some("alice"));
    assert!(snapshot
        .fields
        .iter()
        .any(|field| matches!(field, vaeljs_std::keepass::FieldInfo::Protected { key, .. } if key == "pin")));
    assert_eq!(vault.reveal_field(&entry.uuid, "pin").expect("pin"), "1234");
    assert!(
        vault
            .set_field(&entry.uuid, "Title", "nope", false)
            .is_err()
    );
    vault
        .set_field(&entry.uuid, "custom", "value", false)
        .expect("set field");
    vault
        .remove_field(&entry.uuid, "custom")
        .expect("remove field");
    assert!(vault.remove_field(&entry.uuid, "custom").is_err());

    vault
        .update_entry(
            &entry.uuid,
            &EntryPatch {
                password: Some("changed".to_owned()),
                ..EntryPatch::default()
            },
        )
        .expect("update");
    assert_eq!(
        vault.reveal_password(&entry.uuid).expect("reveal"),
        "changed"
    );
    let history = vault.history(&entry.uuid).expect("history");
    assert!(!history.is_empty());
    let restored = vault.restore_history(&entry.uuid, 0).expect("restore");
    assert_eq!(restored.password.length, CANARY.len());
    assert_eq!(vault.reveal_password(&entry.uuid).expect("reveal"), CANARY);
}

#[test]
fn attachments_round_trip_and_deleted_bytes_are_compacted() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "files".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    vault
        .set_attachment(&entry.uuid, "note.txt", b"attachment-canary".to_vec(), true)
        .expect("attach");
    assert_eq!(
        vault
            .reveal_attachment(&entry.uuid, "note.txt")
            .expect("reveal"),
        b"attachment-canary"
    );
    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let mut reopened = open(&bytes, Limits::standard()).expect("open");
    assert!(
        reopened
            .reveal_attachment(&entry.uuid, "note.txt")
            .expect("reveal")
            .starts_with(b"attachment-canary")
    );
    reopened
        .remove_attachment(&entry.uuid, "note.txt")
        .expect("remove");
    let mut creds = credentials();
    let bytes = reopened.save(&mut creds, &recommended()).expect("save");
    let reopened = open(&bytes, Limits::standard()).expect("open");
    assert!(reopened.db.binary_pool.records().is_empty());
    assert!(reopened.reveal_attachment(&entry.uuid, "note.txt").is_err());
}

#[test]
fn recycle_purge_and_empty_bin() {
    let mut vault = create_vault();
    let root = vault.root_group();
    vault.db.meta.recycle_bin_enabled = true;
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "trash".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    vault
        .delete_entry(&entry.uuid, DeleteOptions::default())
        .expect("recycle");
    let meta = vault.meta();
    let bin = meta.recycle_bin_uuid.expect("bin");
    let bin_info = vault.find_by_uuid(&bin).expect("find").expect("bin");
    let vaeljs_std::keepass::FindResult::Group(bin_info) = bin_info else {
        panic!("expected group");
    };
    assert_eq!(bin_info.name, "Recycle Bin");
    assert!(vault.find_by_uuid(&entry.uuid).expect("find").is_some());
    // Deleting an entry already inside the bin purges it.
    vault
        .delete_entry(&entry.uuid, DeleteOptions::default())
        .expect("purge in bin");
    assert!(vault.find_by_uuid(&entry.uuid).expect("find").is_none());
    assert!(!vault.db.deleted_objects.is_empty());
    assert!(vault.delete_group(&bin, DeleteOptions::default()).is_err());
    assert!(
        vault
            .delete_group(&root.uuid, DeleteOptions::default())
            .is_err()
    );
}

#[test]
fn empty_recycle_bin_counts_and_purges() {
    let mut vault = create_vault();
    let root = vault.root_group();
    vault.db.meta.recycle_bin_enabled = true;
    let first = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "one".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let second = vault
        .create_group(
            &root.uuid,
            &GroupInput {
                name: "two".to_owned(),
                ..GroupInput::default()
            },
        )
        .expect("group");
    vault
        .delete_entry(&first.uuid, DeleteOptions::default())
        .expect("recycle");
    vault
        .delete_group(
            &second.uuid,
            DeleteOptions {
                mode: Some(DeleteMode::Recycle),
            },
        )
        .expect("recycle group");
    assert_eq!(vault.empty_recycle_bin().expect("empty"), 2);
    assert_eq!(vault.empty_recycle_bin().expect("empty again"), 0);
}

#[test]
fn moving_into_a_descendant_is_a_cycle() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let outer = vault
        .create_group(
            &root.uuid,
            &GroupInput {
                name: "outer".to_owned(),
                ..GroupInput::default()
            },
        )
        .expect("outer");
    let inner = vault
        .create_group(
            &outer.uuid,
            &GroupInput {
                name: "inner".to_owned(),
                ..GroupInput::default()
            },
        )
        .expect("inner");
    let error = vault
        .move_node(&outer.uuid, &inner.uuid)
        .expect_err("cycle");
    assert_eq!(error.code(), KeePassErrorCode::Cycle);
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "mobile".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    vault
        .move_node(&entry.uuid, &inner.uuid)
        .expect("move entry");
    let found = vault
        .find_entry_by_path("outer/inner/mobile", PathComparison::AsciiCaseInsensitive)
        .expect("find")
        .expect("present");
    assert_eq!(found.path, "outer/inner/mobile");
}

#[test]
fn path_lookup_is_case_insensitive_by_default() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let group = vault
        .create_group(
            &root.uuid,
            &GroupInput {
                name: "Mixed".to_owned(),
                ..GroupInput::default()
            },
        )
        .expect("group");
    vault
        .create_entry(
            &group.uuid,
            &EntryInput {
                title: "Entry".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    assert!(
        vault
            .find_entry_by_path("mixed/entry", PathComparison::AsciiCaseInsensitive)
            .expect("find")
            .is_some()
    );
    assert!(
        vault
            .find_entry_by_path("mixed/entry", PathComparison::Ordinal)
            .expect("find")
            .is_none()
    );
    assert!(
        vault
            .find_entry_by_path("", PathComparison::AsciiCaseInsensitive)
            .is_err()
    );
    assert_eq!(
        vault
            .find_group_by_path("", PathComparison::AsciiCaseInsensitive)
            .expect("root")
            .expect("root")
            .uuid,
        root.uuid
    );
}

#[test]
fn otp_rfc_vector_and_entry_round_trip() {
    let params = TotpParams {
        secret: SecretInput::Base32("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".to_owned()),
        algorithm: vaeljs_std::keepass::OtpAlgorithmOption::Sha1,
        digits: vaeljs_std::keepass::OtpDigitsOption::Six,
        period: 30,
        encoder: vaeljs_std::keepass::OtpEncoderOption::Standard,
    };
    assert_eq!(totp(&params, 59).expect("totp"), "287082");
    assert!(verify_totp("287082", &params, 59, 1).expect("verify"));

    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "otp".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    vault
        .set_otp(
            &entry.uuid,
            "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example",
        )
        .expect("set otp");
    assert_eq!(vault.totp(&entry.uuid, 59).expect("code"), "287082");
    let config = vaeljs_std::keepass::parse_otp_uri(
        "otpauth://totp/Example:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example",
    )
    .expect("parse");
    assert_eq!(config.secret_length, 20);
    assert_eq!(config.account, "Example:alice");
    assert!(vault.clear_otp(&entry.uuid).expect("clear"));
    assert!(!vault.clear_otp(&entry.uuid).expect("clear again"));
    assert!(vault.totp(&entry.uuid, 59).is_err());
}

#[test]
fn merge_strategies_and_dangling_attachment() {
    let mut target = create_vault();
    let root = target.root_group();
    let entry = target
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "shared".to_owned(),
                username: Some("target".to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let uuid = entry.uuid.clone();

    let mut source = target.snapshot();
    source.db.root.entries[0].set_username_plaintext("source");
    source.db.root.entries[0].times.modified =
        neotales_keepass::KdbxTimestamp::from_unix_seconds(4_000_000_000).unwrap();

    target
        .merge(&source, MergeStrategyOption::KeepTarget)
        .expect("keep target");
    assert_eq!(
        target.reveal_field(&uuid, "UserName").expect("username"),
        "target"
    );
    target
        .merge(&source, MergeStrategyOption::PreferSource)
        .expect("prefer source");
    assert_eq!(
        target.reveal_field(&uuid, "UserName").expect("username"),
        "source"
    );
    target
        .merge(&source, MergeStrategyOption::Newest)
        .expect("newest");

    let mut broken = source.snapshot();
    broken.db.root.entries[0]
        .attachments
        .push(neotales_keepass::Attachment {
            name: "dangling".to_owned(),
            reference: 99,
        });
    let before = target
        .find_entry_by_path("shared", PathComparison::AsciiCaseInsensitive)
        .expect("find")
        .expect("present")
        .username;
    assert!(
        target
            .merge(&broken, MergeStrategyOption::PreferSource)
            .is_err()
    );
    assert_eq!(
        target
            .find_entry_by_path("shared", PathComparison::AsciiCaseInsensitive)
            .expect("find")
            .expect("present")
            .username,
        before
    );
}

#[test]
fn snapshots_are_redacted_and_debug_is_safe() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "redacted".to_owned(),
                username: Some("alice".to_owned()),
                password: Some(CANARY.to_owned()),
                notes: Some("notes-canary".to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let debug = format!("{vault:?}");
    assert!(!debug.contains(CANARY));
    assert!(!debug.contains("notes-canary"));
    assert!(!debug.contains("alice"));
    let listed = vault
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    let text = format!("{listed:?}");
    assert!(!text.contains(CANARY));
    let snapshot = &listed[0];
    assert_eq!(snapshot.password.length, CANARY.len());
    assert_eq!(snapshot.uuid, entry.uuid);
}

#[test]
fn search_returns_non_secret_hits_only() {
    let mut vault = create_vault();
    let root = vault.root_group();
    vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "Alpha".to_owned(),
                username: Some("bob".to_owned()),
                password: Some("needle".to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let hits = vault
        .search("alpha", PathComparison::AsciiCaseInsensitive)
        .expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].field, "title");
    assert!(
        vault
            .search("needle", PathComparison::AsciiCaseInsensitive)
            .expect("search")
            .is_empty()
    );
    assert!(
        vault
            .search(&"a".repeat(257), PathComparison::Ordinal)
            .is_err()
    );
}

#[test]
fn uuid_forms_are_accepted() {
    let uuid = random_uuid().expect("uuid");
    let hex = vaeljs_std::keepass::format_uuid(&uuid);
    assert_eq!(
        vaeljs_std::keepass::format_uuid(&parse_uuid(&hex).expect("hex")),
        hex
    );
    let dashed = format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    );
    assert_eq!(parse_uuid(&dashed).expect("dashed"), uuid);
    assert_eq!(parse_uuid(&uuid.to_base64()).expect("base64"), uuid);
    assert!(parse_uuid("nope").is_err());
}

#[test]
fn kdbx3_deleted_attachments_do_not_resurrect_on_save() {
    fn write_kdbx3(vault: &Vault) -> Vec<u8> {
        let mut credentials = credentials();
        let mut bytes = Vec::new();
        neotales_keepass::KdbxFile::save_kdbx3(
            &vault.db,
            &mut bytes,
            &mut credentials,
            neotales_keepass::Kdbx3WriteOptions::default(),
            &Limits::standard().read,
        )
        .expect("save kdbx3");
        bytes
    }
    fn pool_contains(vault: &Vault, needle: &[u8]) -> bool {
        // BinaryRecord bytes are encapsulated in neotales-keepass 0.1;
        // reveal each record inside a short-lived callback to scan it.
        vault.db.binary_pool.records().iter().any(|record| {
            record
                .with_revealed_bytes(|bytes| {
                    bytes.windows(needle.len()).any(|window| window == needle)
                })
                .unwrap_or(false)
        })
    }

    let keep = b"keep-attachment-canary";
    let gone = b"deleted-attachment-canary";

    let mut source = create_vault();
    let root = source.root_group();
    let entry = source
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "files".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    source
        .set_attachment(&entry.uuid, "keep.txt", keep.to_vec(), true)
        .expect("keep");
    source
        .set_attachment(&entry.uuid, "gone.txt", gone.to_vec(), true)
        .expect("gone");
    let kdbx3 = write_kdbx3(&source);

    // Partial deletion: removing one attachment from the KDBX 3 vault must
    // not write the deleted bytes back on save. (0.1 keeps a single binary
    // pool across formats, so there is no legacy vector to resurrect from;
    // `Limits::standard` enables `allow_kdbx3` to open the fixture.)
    let mut legacy = open(&kdbx3, Limits::standard()).expect("open kdbx3");
    assert_eq!(legacy.db.binary_pool.len(), 2);
    legacy
        .remove_attachment(&entry.uuid, "gone.txt")
        .expect("remove one");
    let mut creds = credentials();
    let bytes = legacy
        .save(&mut creds, &recommended())
        .expect("save partial");
    assert!(!bytes.windows(gone.len()).any(|window| window == gone));
    let reopened = open(&bytes, Limits::standard()).expect("reopen");
    assert_eq!(reopened.db.binary_pool.len(), 1);
    assert!(!pool_contains(&reopened, gone));
    assert!(
        reopened
            .reveal_attachment(&entry.uuid, "keep.txt")
            .expect("keep survived")
            == keep
    );
    assert!(reopened.reveal_attachment(&entry.uuid, "gone.txt").is_err());

    // Deleting the last attachment: the empty pool must save as empty.
    let mut single = create_vault();
    let root = single.root_group();
    let entry = single
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "files".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    single
        .set_attachment(&entry.uuid, "gone.txt", gone.to_vec(), true)
        .expect("gone");
    let kdbx3 = write_kdbx3(&single);
    let mut legacy = open(&kdbx3, Limits::standard()).expect("open kdbx3");
    assert_eq!(legacy.db.binary_pool.len(), 1);
    legacy
        .remove_attachment(&entry.uuid, "gone.txt")
        .expect("remove last");
    let mut creds = credentials();
    let bytes = legacy.save(&mut creds, &recommended()).expect("save empty");
    assert!(!bytes.windows(gone.len()).any(|window| window == gone));
    let reopened = open(&bytes, Limits::standard()).expect("reopen");
    assert!(reopened.db.binary_pool.is_empty());
    assert!(!pool_contains(&reopened, gone));
    assert!(reopened.reveal_attachment(&entry.uuid, "gone.txt").is_err());
}

#[test]
fn unprotected_otp_fields_are_redacted_and_cleared() {
    let seed = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "otp".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    vault
        .set_field(
            &entry.uuid,
            "otp",
            &format!("otpauth://totp/Example:alice?secret={seed}"),
            false,
        )
        .expect("unprotected otp");
    vault
        .set_field(&entry.uuid, "TimeOtp-Secret-Base32", seed, false)
        .expect("unprotected fallback");
    vault
        .set_field(&entry.uuid, "TimeOtp-Secret-Hex", seed, false)
        .expect("hex fallback");
    vault
        .set_field(&entry.uuid, "HmacOtp-Secret", seed, false)
        .expect("hotp secret");
    vault
        .set_field(&entry.uuid, "TOTP Seed", seed, false)
        .expect("totp seed");
    vault
        .set_field(&entry.uuid, "TOTP Settings", "30;6", false)
        .expect("totp settings");
    vault
        .update_entry(
            &entry.uuid,
            &EntryPatch {
                notes: Some("changed".to_owned()),
                ..EntryPatch::default()
            },
        )
        .expect("push history");

    let listed = vault
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    assert!(listed[0].has_otp);
    let listed_json = vaeljs_std::keepass::json::entry_list(&listed).expect("json");
    assert!(!listed_json.contains(seed));
    let found = vault
        .find_entry_by_path("otp", PathComparison::AsciiCaseInsensitive)
        .expect("find")
        .expect("present");
    assert!(!vaeljs_std::keepass::json::entry_info(&found).contains(seed));
    let history = vault.history(&entry.uuid).expect("history");
    assert!(!history.is_empty());
    for snapshot in &history {
        assert!(!vaeljs_std::keepass::json::entry_info(snapshot).contains(seed));
    }

    assert!(vault.clear_otp(&entry.uuid).expect("clear"));
    let after = vault
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    assert!(!after[0].has_otp);
    assert!(
        !vaeljs_std::keepass::json::entry_list(&after)
            .expect("json")
            .contains(seed)
    );
    let id = parse_uuid(&entry.uuid).expect("uuid");
    let live = vault.db.find_entry(id).expect("live entry");
    for key in [
        "otp",
        "TimeOtp-Secret-Base32",
        "TimeOtp-Secret-Hex",
        "HmacOtp-Secret",
        "TOTP Seed",
        "TOTP Settings",
    ] {
        assert!(live.field(key).is_none(), "{key} survived clear_otp");
        assert!(
            live.history
                .iter()
                .all(|snapshot| snapshot.field(key).is_none()),
            "{key} survived in history"
        );
    }
    assert!(vault.totp(&entry.uuid, 59).is_err());

    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let reopened = open(&bytes, Limits::standard()).expect("reopen");
    let listed = reopened
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    assert!(!listed[0].has_otp);
    assert!(
        reopened
            .reveal_field(&entry.uuid, "TimeOtp-Secret-Base32")
            .is_err()
    );
}

#[test]
fn protect_title_redacts_snapshot_titles_and_paths() {
    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "title-secret".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    let listed = vault
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    assert_eq!(listed[0].title, "title-secret");
    vault.db.meta.protect_title = true;
    let listed = vault
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    assert!(!listed[0].title.contains("title-secret"));
    assert!(!listed[0].path.contains("title-secret"));
    let json_text = vaeljs_std::keepass::json::entry_info(&listed[0]);
    assert!(!json_text.contains("title-secret"));
    assert!(
        vault
            .search("title-secret", PathComparison::Ordinal)
            .expect("search")
            .is_empty()
    );
    // `revealField` is the explicit reveal and still returns the title.
    assert_eq!(
        vault.reveal_field(&entry.uuid, "Title").expect("reveal"),
        "title-secret"
    );

    // A protected `Title` field redacts even when `meta.protectTitle` is off.
    vault.db.meta.protect_title = false;
    let id = parse_uuid(&entry.uuid).expect("uuid");
    let live = vault
        .db
        .root
        .entries
        .iter_mut()
        .find(|candidate| candidate.id == id)
        .expect("entry");
    live.set_field(neotales_keepass::Field::from_protected(
        "Title",
        neotales_keepass::ProtectedValue::from_text("title-secret"),
    ));
    let listed = vault
        .list_entries(ListOptions {
            group: None,
            recursive: true,
        })
        .expect("list");
    assert!(!listed[0].title.contains("title-secret"));
    assert!(!listed[0].path.contains("title-secret"));
    assert!(
        vault
            .search("title-secret", PathComparison::Ordinal)
            .expect("search")
            .is_empty()
    );
}

#[test]
fn new_database_has_bounded_history() {
    let vault = create_vault();
    let meta = vault.meta();
    assert_eq!(meta.history_max_items, Some(10));
    assert_eq!(meta.history_max_size, Some(6 * 1024 * 1024));

    let mut vault = create_vault();
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "edited".to_owned(),
                password: Some("p0".to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    for index in 1..=20 {
        vault
            .update_entry(
                &entry.uuid,
                &EntryPatch {
                    password: Some(format!("p{index}")),
                    ..EntryPatch::default()
                },
            )
            .expect("update");
    }
    assert!(vault.history(&entry.uuid).expect("history").len() <= 10);
}

#[test]
fn merge_respects_the_entry_budget() {
    let limits = Limits::standard()
        .apply(&KeePassLimits {
            max_entries: Some(3),
            ..KeePassLimits::default()
        })
        .expect("limits");
    let mut target = Vault::create(limits, Some("target".to_owned()), None).expect("target");
    let root = target.root_group();
    for index in 0..2 {
        target
            .create_entry(
                &root.uuid,
                &EntryInput {
                    title: format!("target-{index}"),
                    ..EntryInput::default()
                },
            )
            .expect("entry");
    }
    let mut source = create_vault();
    let source_root = source.root_group();
    for index in 0..2 {
        source
            .create_entry(
                &source_root.uuid,
                &EntryInput {
                    title: format!("source-{index}"),
                    ..EntryInput::default()
                },
            )
            .expect("entry");
    }
    let error = target
        .merge(&source, MergeStrategyOption::KeepTarget)
        .expect_err("merge must respect max_entries");
    assert_eq!(error.code(), KeePassErrorCode::Limit);
}

#[test]
fn secret_inputs_debug_is_redacted() {
    let credentials_input = CredentialInput {
        password: Some(CANARY.to_owned()),
        key_file: Some(zeroize::Zeroizing::new(vec![9u8; 32])),
        key_file_path: None,
    };
    let debug = format!("{credentials_input:?}");
    assert!(!debug.contains(CANARY));
    assert!(debug.contains("redacted"));

    let entry_input = EntryInput {
        title: "mail".to_owned(),
        password: Some(CANARY.to_owned()),
        fields: vec![vaeljs_std::keepass::FieldInput {
            key: "pin".to_owned(),
            value: CANARY.to_owned(),
            protected: true,
        }],
        ..EntryInput::default()
    };
    let debug = format!("{entry_input:?}");
    assert!(!debug.contains(CANARY));

    let secret = SecretInput::Base32(CANARY.to_owned());
    assert!(!format!("{secret:?}").contains(CANARY));
    let params = TotpParams {
        secret: SecretInput::Base32(CANARY.to_owned()),
        algorithm: vaeljs_std::keepass::OtpAlgorithmOption::Sha1,
        digits: vaeljs_std::keepass::OtpDigitsOption::Six,
        period: 30,
        encoder: vaeljs_std::keepass::OtpEncoderOption::Standard,
    };
    assert!(!format!("{params:?}").contains(CANARY));
}

#[cfg(unix)]
#[test]
fn file_helpers_refuse_symlinks_and_write_0600() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempfile::tempdir().expect("temp dir");
    let destination = dir.path().join("vault.kdbx");
    let mut vault = create_vault();
    let mut creds = credentials();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    vaeljs_std::keepass::file::write_vault(destination.to_str().expect("path"), &bytes)
        .expect("write");
    let mode = std::fs::metadata(&destination)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let read = vaeljs_std::keepass::file::read_vault(
        destination.to_str().expect("path"),
        Limits::standard().read.max_input_bytes,
    )
    .expect("read");
    assert_eq!(read, bytes);

    let link = dir.path().join("link.kdbx");
    symlink(&destination, &link).expect("symlink");
    let error = vaeljs_std::keepass::file::read_vault(
        link.to_str().expect("path"),
        Limits::standard().read.max_input_bytes,
    )
    .expect_err("symlink read");
    assert_eq!(error.code(), KeePassErrorCode::UnsafePath);
    let error =
        vaeljs_std::keepass::file::write_vault(link.to_str().expect("path"), b"replacement")
            .expect_err("symlink write");
    assert_eq!(error.code(), KeePassErrorCode::UnsafePath);
    assert_eq!(std::fs::read(&destination).expect("unchanged"), bytes);
    assert_eq!(std::fs::read(&link).expect("link target"), bytes);
}

#[test]
fn lowering_max_binary_bytes_clamps_per_record_cap_and_validates() {
    for profile in [
        KeePassLimitsProfile::Standard,
        KeePassLimitsProfile::Trusted,
    ] {
        let limits = profile
            .limits()
            .apply(&KeePassLimits {
                max_binary_bytes: Some(1024),
                ..KeePassLimits::default()
            })
            .expect("lowering maxBinaryBytes to 1024 must validate");
        assert_eq!(limits.read.max_binary_bytes, 1024);
        assert!(limits.read.max_binary_record_bytes <= 1024);
    }
    // End-to-end through vault creation with the lowered limits.
    let limits = Limits::standard()
        .apply(&KeePassLimits {
            max_binary_bytes: Some(1024),
            ..KeePassLimits::default()
        })
        .expect("apply lowered limits");
    let _vault = Vault::create(limits, Some("vault".to_owned()), None).expect("create vault");
}

#[test]
fn pre_1970_and_out_of_range_expiries_clamp_to_kdbx_calendar() {
    let mut vault = create_vault();
    let root = vault.root_group();

    // Negative Unix millis (1969-12-31) must not corrupt to the Unix epoch.
    let negative = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "neg".to_owned(),
                expires: Some(Some(-5000.0)),
                ..EntryInput::default()
            },
        )
        .expect("negative expiry entry");
    assert_eq!(negative.times.expires, Some(-5000));

    // Far-future millis beyond 9999-12-31 must clamp to the KDBX maximum
    // (253_402_300_799 Unix seconds) so a later save does not fail.
    let huge = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "huge".to_owned(),
                expires: Some(Some(253_402_300_800_000.0)),
                ..EntryInput::default()
            },
        )
        .expect("huge expiry entry");
    assert_eq!(huge.times.expires, Some(253_402_300_799_000));

    let mut creds = credentials();
    vault
        .save(&mut creds, &recommended())
        .expect("save with clamped expiry");
}

#[test]
fn protected_value_debug_does_not_print_text() {
    let value = neotales_keepass::ProtectedValue::from_text_protected(CANARY.to_owned())
        .expect("protected");
    let debug = format!("{value:?}");
    assert!(!debug.contains(CANARY));
    assert!(debug.contains("len"));
    let mut buffer = Cursor::new(Vec::new());
    use std::io::Write;
    buffer.write_all(debug.as_bytes()).expect("write");
}

#[test]
fn loaded_version_distinguishes_kdbx_minor() {
    let mut created = create_vault();
    assert_eq!(created.meta().loaded_version, None);
    let mut creds = credentials();
    let saved = created.save(&mut creds, &recommended()).expect("save");
    let opened = open(&saved, Limits::standard()).expect("open 4.1");
    assert_eq!(opened.meta().loaded_version, Some("4.1"));

    let legacy_bytes = {
        let vault = create_vault();
        let mut creds = credentials();
        let mut output = Vec::new();
        neotales_keepass::KdbxFile::save_kdbx3(
            &vault.db,
            &mut output,
            &mut creds,
            neotales_keepass::Kdbx3WriteOptions::default(),
            &Limits::standard().read,
        )
        .expect("kdbx3");
        let _ = vault;
        output
    };
    let legacy = open(&legacy_bytes, Limits::standard()).expect("open 3.1");
    assert_eq!(legacy.meta().loaded_version, Some("3.1"));
}

#[test]
fn merge_with_a_copy_of_itself_uses_the_union() {
    let limits = Limits::standard()
        .apply(&KeePassLimits {
            max_entries: Some(4),
            ..KeePassLimits::default()
        })
        .expect("limits");
    let mut vault = Vault::create(limits, Some("self".to_owned()), None).expect("create");
    let root = vault.root_group();
    for index in 0..2 {
        vault
            .create_entry(
                &root.uuid,
                &EntryInput {
                    title: format!("item-{index}"),
                    ..EntryInput::default()
                },
            )
            .expect("entry");
    }
    let copy = vault.snapshot();
    vault
        .merge(&copy, MergeStrategyOption::KeepTarget)
        .expect("merging a copy must not sum both trees");
}

#[test]
fn create_entry_enforces_max_entries_without_counting_history() {
    let limits = Limits::standard()
        .apply(&KeePassLimits {
            max_entries: Some(2),
            ..KeePassLimits::default()
        })
        .expect("limits");
    let mut vault = Vault::create(limits, Some("cap".to_owned()), None).expect("create");
    let root = vault.root_group();
    let entry = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "only".to_owned(),
                password: Some("one".to_owned()),
                ..EntryInput::default()
            },
        )
        .expect("first entry fits root+entry");
    let error = vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "overflow".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect_err("second entry exceeds the cap");
    assert_eq!(error.code(), KeePassErrorCode::Limit);
    for index in 0..5 {
        vault
            .update_entry(
                &entry.uuid,
                &EntryPatch {
                    password: Some(format!("pw-{index}")),
                    ..EntryPatch::default()
                },
            )
            .expect("history must not consume max_entries");
    }
}

#[test]
fn search_ordinal_is_case_sensitive() {
    let mut vault = create_vault();
    let root = vault.root_group();
    vault
        .create_entry(
            &root.uuid,
            &EntryInput {
                title: "Alpha".to_owned(),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    assert!(
        vault
            .search("alpha", PathComparison::Ordinal)
            .expect("ordinal")
            .is_empty()
    );
    assert_eq!(
        vault
            .search("Alpha", PathComparison::Ordinal)
            .expect("ordinal hit")
            .len(),
        1
    );
    assert_eq!(
        vault
            .search("alpha", PathComparison::AsciiCaseInsensitive)
            .expect("folded")
            .len(),
        1
    );
}

#[test]
fn incremental_json_cap_includes_envelope_overhead() {
    use vaeljs_std::keepass::json::{
        BoundedJsonWriter, MAX_JSON_OUTPUT_BYTES, OK_ARRAY_PREFIX, OK_ARRAY_SUFFIX_LEN,
    };

    assert_eq!(MAX_JSON_OUTPUT_BYTES, 64 * 1024 * 1024);
    let item = "\"x\"";
    let envelope = OK_ARRAY_PREFIX.len() + OK_ARRAY_SUFFIX_LEN;
    let tight = envelope + item.len() - 1;
    let mut writer = BoundedJsonWriter::begin_ok_array_limited(tight).expect("envelope fits");
    let error = writer
        .push_raw_item(item)
        .expect_err("item that fits a body-only budget must fail once the envelope is reserved");
    assert_eq!(error.code(), KeePassErrorCode::Limit);
    assert_eq!(error.message(), "JSON output exceeds the configured limit");

    let exact = envelope + item.len();
    let mut writer = BoundedJsonWriter::begin_ok_array_limited(exact).expect("exact envelope");
    writer.push_raw_item(item).expect("item fits with envelope");
    let text = writer.finish().expect("close envelope");
    assert_eq!(text.len(), exact);
    assert!(text.starts_with(OK_ARRAY_PREFIX));
    assert!(text.ends_with("]}"));

    let mut vault = create_vault();
    let root = vault.root_group();
    let group = vault
        .create_group(
            &root.uuid,
            &GroupInput {
                name: "mail".to_owned(),
                ..GroupInput::default()
            },
        )
        .expect("group");
    let entry = vault
        .create_entry(
            &group.uuid,
            &EntryInput {
                title: "alpha".to_owned(),
                username: Some("alice".to_owned()),
                notes: Some("note".to_owned()),
                tags: Some(vec!["work".to_owned()]),
                ..EntryInput::default()
            },
        )
        .expect("entry");
    vault
        .update_entry(
            &entry.uuid,
            &EntryPatch {
                notes: Some("changed".to_owned()),
                ..EntryPatch::default()
            },
        )
        .expect("history");
    let options = ListOptions {
        group: None,
        recursive: true,
    };
    let listed = vault.list_entries(options).expect("list");
    let via_vec = vaeljs_std::keepass::json::ok_entry_list(&listed).expect("vec json");
    let via_stream = vault.list_entries_json(options).expect("stream json");
    assert_eq!(via_stream, via_vec);
    let groups = vault.list_groups(options).expect("groups");
    assert_eq!(
        vault.list_groups_json(options).expect("stream groups"),
        vaeljs_std::keepass::json::ok_group_list(&groups).expect("group json")
    );
    let hits = vault
        .search("alpha", PathComparison::Ordinal)
        .expect("hits");
    assert_eq!(
        vault
            .search_json("alpha", PathComparison::Ordinal)
            .expect("stream hits"),
        vaeljs_std::keepass::json::ok_search_hits(&hits).expect("hit json")
    );
    let history = vault.history(&entry.uuid).expect("history");
    assert_eq!(
        vault.history_json(&entry.uuid).expect("stream history"),
        vaeljs_std::keepass::json::ok_entry_list(&history).expect("history json")
    );
}

#[test]
fn serialize_preview_does_not_mutate_live_format_before_write() {
    // A failed file write after serialization must not re-stamp the live
    // vault: serialize_preview reports the kdbx3 format without applying
    // it, and a subsequent applying save still writes KDBX 4.1.
    let mut vault = create_vault();
    let mut creds = credentials();
    let bytes41 = vault.save(&mut creds, &recommended()).expect("save 4.1");
    let mut opened = open(&bytes41, Limits::standard()).expect("open 4.1");
    assert_eq!(opened.meta().loaded_version, Some("4.1"));

    let mut creds = credentials();
    let preview = opened
        .serialize_preview(
            &mut creds,
            &SaveOptions {
                preset: SavePreset::Kdbx3,
                overrides: SaveOverrides::default(),
            },
        )
        .expect("kdbx3 preview");
    let (preview_bytes, _, preview_version, _, _) = preview.into_saved();
    assert_eq!(preview_version, Some("3.1"));
    assert_eq!(
        open(&preview_bytes, Limits::standard())
            .expect("open preview")
            .meta()
            .loaded_version,
        Some("3.1")
    );
    // The live vault is untouched by the preview.
    assert_eq!(opened.meta().loaded_version, Some("4.1"));

    // Simulating the failed write (no apply) followed by a normal save
    // still produces KDBX 4.1 bytes.
    let mut creds = credentials();
    let bytes = opened
        .save(&mut creds, &recommended())
        .expect("save after preview");
    assert_eq!(
        open(&bytes, Limits::standard())
            .expect("reopen")
            .meta()
            .loaded_version,
        Some("4.1")
    );
}

#[test]
fn serialize_preview_then_apply_installs_kdbx3_state() {
    let mut vault = create_vault();
    let mut creds = credentials();
    let bytes41 = vault.save(&mut creds, &recommended()).expect("save 4.1");
    let mut opened = open(&bytes41, Limits::standard()).expect("open 4.1");

    let mut creds = credentials();
    let preview = opened
        .serialize_preview(
            &mut creds,
            &SaveOptions {
                preset: SavePreset::Kdbx3,
                overrides: SaveOverrides::default(),
            },
        )
        .expect("kdbx3 preview");
    let (bytes, write_options, version, rounds, compression) = preview.into_saved();
    assert_eq!(opened.meta().loaded_version, Some("4.1"));
    opened.apply_saved_format(write_options, version, rounds, compression);
    assert_eq!(opened.meta().loaded_version, Some("3.1"));
    assert!(!bytes.is_empty());
}

#[test]
fn resolve_key_file_once_captures_bytes_and_clears_path() {
    let dir = std::env::temp_dir().join(format!(
        "vael-keepass-resolve-{}-{}",
        std::process::id(),
        "once"
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let key_path = dir.join("key.bin");
    std::fs::write(&key_path, [7u8; 32]).expect("write key file");
    let mut input = CredentialInput {
        password: Some(PASSWORD.to_owned()),
        key_file: None,
        key_file_path: Some(key_path.to_str().expect("path").to_owned()),
    };
    vaeljs_std::keepass::resolve_key_file_once(&mut input).expect("resolve once");
    assert!(
        input.key_file_path.is_none(),
        "path must be cleared after resolution"
    );
    assert_eq!(input.key_file.as_ref().map_or(0, |bytes| bytes.len()), 32);

    // Rewriting and deleting the file afterwards cannot change the
    // already-resolved key material.
    std::fs::write(&key_path, [9u8; 32]).expect("rewrite key file");
    std::fs::remove_file(&key_path).expect("remove key file");
    let mut creds = build_credentials(&input).expect("credentials from resolved bytes");
    let mut vault = create_vault();
    let bytes = vault.save(&mut creds, &recommended()).expect("save");
    let mut reopen_creds = build_credentials(&input).expect("reopen credentials");
    let reopened = Vault::open(&bytes, &mut reopen_creds, Limits::standard()).expect("open");
    assert_eq!(reopened.meta().loaded_version, Some("4.1"));
    let _ = std::fs::remove_dir_all(&dir);
}
