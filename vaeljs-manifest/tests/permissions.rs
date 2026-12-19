/// Canonical tempdir root with any Windows verbatim (`\\?\`) prefix
/// stripped. Canonicalizing expands 8.3 short components in the
/// temp root (for example `RUNNER~1` on Windows CI runners) and
/// symlinked roots (for example `/var` -> `/private/var` on macOS)
/// before the path anchors permission selectors or guest `ROOT`
/// strings; guest-supplied selectors keep their short-name rejection.
fn canonical_temp_root(dir: &tempfile::TempDir) -> PathBuf {
    let canonical = std::fs::canonicalize(dir.path()).expect("canonical temp dir");
    let Some(text) = canonical.to_str() else {
        return canonical;
    };
    for (verbatim, unc) in [(r"\\?\UNC\", r"\\"), ("//?/UNC/", "//")] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            return PathBuf::from(format!("{unc}{rest}"));
        }
    }
    for verbatim in [r"\\?\", "//?/"] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            if rest.len() >= 3
                && rest.as_bytes()[0].is_ascii_alphabetic()
                && rest.as_bytes()[1] == b':'
                && matches!(rest.as_bytes()[2], b'\\' | b'/')
            {
                return PathBuf::from(rest);
            }
            return canonical;
        }
    }
    canonical
}

use std::path::{Path, PathBuf};

use vaeljs_manifest::{EntryDiscovery, Error, MANIFEST_FILE_NAME, Manifest};
use vaeljs_module_policy::permissions::{Effect, PermissionDomain, Verb};

#[test]
fn parses_permissions_example_and_expands_env_read() {
    let manifest = Manifest::parse(
        r#"
        {
            "name": "@scope/example",
            "permissions": {
                // Comments and trailing commas obey the manifest JSONC rules.
                "allow": [
                    { "domain": "fs", "verbs": ["read", "list"], "target": "tree:./inputs" },
                    { "domain": "env", "verbs": ["read"], "target": "glob:APP_*" },
                    { "domain": "sys", "verbs": ["stdout", "stderr"], "target": "resource:stdio" },
                ],
                "deny": [
                    { "domain": "env", "verbs": ["read"], "target": "key:APP_PRIVATE" },
                ],
            },
        }
        "#,
    )
    .expect("valid manifest");

    let allow = manifest.permissions.allow.as_ref().expect("allow present");
    assert_eq!(allow.len(), 3);
    assert_eq!(allow[0].domain, PermissionDomain::Fs);
    assert_eq!(
        allow[0].verbs,
        vec![
            Verb::Fs(vaeljs_module_policy::permissions::FsVerb::Read),
            Verb::Fs(vaeljs_module_policy::permissions::FsVerb::List)
        ]
    );
    assert_eq!(allow[0].target.as_deref(), Some("tree:./inputs"));
    // Relative target keeps its spelling; resolution happens with a real base.
    let resolved = allow[0].to_rule(Effect::Allow, Path::new("/work")).unwrap();
    assert_eq!(
        resolved.selector().unwrap().to_string(),
        "tree:/work/inputs"
    );

    // env=read expands to read+list in both allow and deny.
    assert_eq!(
        allow[1].verbs,
        vec![
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::Read),
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::List)
        ]
    );
    assert_eq!(allow[1].target.as_deref(), Some("glob:APP_*"));
    assert_eq!(
        allow[2].verbs,
        vec![
            Verb::Sys(vaeljs_module_policy::permissions::SysVerb::Stdout),
            Verb::Sys(vaeljs_module_policy::permissions::SysVerb::Stderr)
        ]
    );
    assert_eq!(allow[2].target.as_deref(), Some("resource:stdio"));

    let deny = &manifest.permissions.deny;
    assert_eq!(deny.len(), 1);
    assert_eq!(
        deny[0].verbs,
        vec![
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::Read),
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::List)
        ]
    );
    assert_eq!(deny[0].target.as_deref(), Some("key:APP_PRIVATE"));
    assert!(!manifest.permissions.is_empty());
}

#[test]
fn omitted_empty_and_empty_arrays_are_distinct() {
    let omitted = Manifest::parse(r#"{"name":"@a/b"}"#).expect("valid");
    assert!(omitted.permissions.allow.is_none());
    assert!(omitted.permissions.deny.is_empty());
    assert!(omitted.permissions.is_empty());

    let empty_object = Manifest::parse(r#"{"name":"@a/b","permissions":{}}"#).expect("valid");
    assert_eq!(empty_object.permissions, omitted.permissions);

    let empty_allow =
        Manifest::parse(r#"{"name":"@a/b","permissions":{"allow":[],"deny":[]}}"#).expect("valid");
    assert_eq!(empty_allow.permissions.allow, Some(Vec::new()));
    assert!(empty_allow.permissions.deny.is_empty());
    assert!(!empty_allow.permissions.is_empty());
}

#[test]
fn rule_fields_default_when_omitted() {
    let manifest = Manifest::parse(r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs"}]}}"#)
        .expect("valid");
    let rule = &manifest.permissions.allow.as_ref().unwrap()[0];
    assert_eq!(rule.domain, PermissionDomain::Fs);
    assert_eq!(rule.target, None);
    assert_eq!(rule.verbs, PermissionDomain::Fs.verbs().to_vec());
    let resolved = rule.to_rule(Effect::Allow, Path::new("/")).unwrap();
    assert!(resolved.selector().is_none());
    assert!(resolved.verbs().unwrap().len() >= 7);
}

#[test]
fn rejects_nulls_unknown_fields_and_bad_types_without_echoing_values() {
    let cases = [
        r#"{"name":"@a/b","permissions":null}"#,
        r#"{"name":"@a/b","permissions":[]}"#,
        r#"{"name":"@a/b","permissions":{"allow":null}}"#,
        r#"{"name":"@a/b","permissions":{"deny":null}}"#,
        r#"{"name":"@a/b","permissions":{"allow":{}}}"#,
        r#"{"name":"@a/b","permissions":{"deny":"nope"}}"#,
        r#"{"name":"@a/b","permissions":{"unknown":[]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[null]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","target":null}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":null}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":["read",null]}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":null}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":123}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"target":"key:X"}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","hooks":[]}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","include":"./x"}]}}"#,
        r#"{"name":"@a/b","permissions":{"deny":[{"domain":"net","target":null}]}}"#,
    ];
    for text in cases {
        let error = Manifest::parse(text).expect_err(text);
        assert!(
            matches!(
                error,
                Error::InvalidField {
                    field: "permissions",
                    ..
                }
            ),
            "{text}: {error}"
        );
    }

    let secret = "TOPSECRETVALUE";
    let text = format!(
        r#"{{"name":"@a/b","permissions":{{"allow":[{{"domain":"env","verbs":["read"],"target":"key:BAD={secret}"}}]}}}}"#
    );
    let error = Manifest::parse(&text).expect_err("invalid env key");
    assert!(
        matches!(
            error,
            Error::InvalidField {
                field: "permissions",
                ..
            }
        ),
        "{error}"
    );
    assert!(!error.to_string().contains(secret), "{error}");
}

#[test]
fn rejects_duplicate_keys_anywhere() {
    let cases = [
        r#"{"name":"@a/b","permissions":{"allow":[],"allow":[]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","domain":"env"}]}}"#,
        r#"{"name":"@a/b","permissions":{"deny":[{"domain":"env","verbs":["read"],"verbs":["write"]}]}}"#,
    ];
    for text in cases {
        let error = Manifest::parse(text).expect_err(text);
        assert!(
            matches!(error, Error::DuplicateKey { .. }),
            "{text}: {error}"
        );
    }
}

#[test]
fn reuses_module_policy_validation_for_domains_verbs_and_targets() {
    let cases = [
        // Empty verbs when present.
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":[]}]}}"#,
        // Unknown domain.
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"bogus"}]}}"#,
        // Verb from another domain.
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":["stdout"]}]}}"#,
        // Duplicate verb.
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":["read","read"]}]}}"#,
        // Malformed selector kind / target.
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"env","target":"HOME"}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"env","target":"key:A=B"}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"net","verbs":["connect"],"target":"host:"}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"run","verbs":["kill"],"target":"bin:/bin/sh"}]}}"#,
        r#"{"name":"@a/b","permissions":{"deny":[{"domain":"sys","verbs":["stdout"],"target":"resource:cpu"}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"native","verbs":["load"],"target":"addon:./x.so"}]}}"#,
    ];
    for text in cases {
        let error = Manifest::parse(text).expect_err(text);
        assert!(
            matches!(
                error,
                Error::InvalidField {
                    field: "permissions",
                    ..
                }
            ),
            "{text}: {error}"
        );
    }
}

#[test]
fn allows_any_domain_and_verb_combination_that_has_no_mismatched_kind() {
    let manifest = Manifest::parse(
        r#"{
            "name": "@a/b",
            "permissions": {
                "allow": [
                    { "domain": "run", "verbs": ["spawn", "shell"], "target": "bin:/bin/sh" },
                    { "domain": "ffi", "verbs": ["memory"], "target": "image:raw" },
                    { "domain": "sys", "verbs": ["host"], "target": "op:vael:tasks#ping" },
                    { "domain": "sys", "verbs": ["stdout"], "target": "resource:stdio" },
                    { "domain": "run", "target": null }
                ]
            }
        }"#,
    );
    assert!(manifest.is_err());
    let manifest = Manifest::parse(
        r#"{
            "name": "@a/b",
            "permissions": {
                "allow": [
                    { "domain": "run", "verbs": ["spawn", "shell"], "target": "bin:/bin/sh" },
                    { "domain": "ffi", "verbs": ["memory"], "target": "image:raw" },
                    { "domain": "sys", "verbs": ["host"], "target": "op:vael:tasks#ping" },
                    { "domain": "sys", "verbs": ["stdout"], "target": "resource:stdio" },
                    { "domain": "run" }
                ],
                "deny": [
                    { "domain": "env", "verbs": ["read", "write"], "target": "glob:APP_*" }
                ]
            }
        }"#,
    )
    .expect("valid permissions");
    assert_eq!(manifest.permissions.allow.unwrap().len(), 5);
    assert_eq!(manifest.permissions.deny.len(), 1);
    assert_eq!(
        manifest.permissions.deny[0].verbs,
        vec![
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::Read),
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::List),
            Verb::Env(vaeljs_module_policy::permissions::EnvVerb::Write)
        ]
    );
}

#[test]
fn permissions_limits_are_enforced() {
    let mut rules = Vec::new();
    for index in 0..=vaeljs_module_policy::permissions::MAX_RULES_PER_LAYER {
        rules.push(format!(
            r#"{{"domain":"env","verbs":["write"],"target":"key:K{index}"}}"#
        ));
    }
    let text = format!(
        r#"{{"name":"@a/b","permissions":{{"allow":[{}]}}}}"#,
        rules.join(",")
    );
    let error = Manifest::parse(&text).expect_err("over rule limit");
    assert!(
        matches!(
            error,
            Error::InvalidField {
                field: "permissions",
                ..
            }
        ),
        "{error}"
    );

    let mut allowed_rules =
        rules[..vaeljs_module_policy::permissions::MAX_RULES_PER_LAYER].to_vec();
    allowed_rules.truncate(vaeljs_module_policy::permissions::MAX_RULES_PER_LAYER);
    let text = format!(
        r#"{{"name":"@a/b","permissions":{{"allow":[{}]}}}}"#,
        allowed_rules.join(",")
    );
    let manifest = Manifest::parse(&text).expect("maximum rule count is allowed");
    assert_eq!(
        manifest.permissions.allow.unwrap().len(),
        vaeljs_module_policy::permissions::MAX_RULES_PER_LAYER
    );
}

#[test]
fn manifest_clone_and_equality_include_permissions() {
    let a = Manifest::parse(
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","target":"tree:./in"}]}}"#,
    )
    .expect("valid");
    let b = Manifest::parse(
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","target":"tree:./out"}]}}"#,
    )
    .expect("valid");
    assert_ne!(a.permissions, b.permissions);
    assert_eq!(a.clone(), a);
}

#[test]
fn manifest_rejects_native_allow_but_accepts_native_deny() {
    for text in [
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"native"}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"native","verbs":["load"]}]}}"#,
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"native","verbs":["load"],"target":"addon:/work/a.node"}]}}"#,
    ] {
        let error = Manifest::parse(text).expect_err(text);
        assert!(
            matches!(
                error,
                Error::InvalidField {
                    field: "permissions",
                    ..
                }
            ),
            "{text}: {error}"
        );
    }

    let manifest = Manifest::parse(
        r#"{
            "name": "@a/b",
            "permissions": {
                "deny": [
                    { "domain": "native" },
                    { "domain": "native", "verbs": ["load"], "target": "addon:/work/a.node" }
                ]
            }
        }"#,
    )
    .expect("native deny is allowed");
    assert_eq!(manifest.permissions.deny.len(), 2);
    assert_eq!(
        manifest.permissions.deny[0].domain,
        PermissionDomain::Native
    );
    assert!(manifest.permissions.allow.is_none());

    let manifest = Manifest::parse(
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":["read"]}]}}"#,
    )
    .expect("non-native allow is allowed");
    assert_eq!(manifest.permissions.allow.unwrap().len(), 1);
}

#[test]
fn permission_rule_cap_counts_duplicates_before_pushing() {
    let duplicate = r#"{"domain":"env","verbs":["read"],"target":"key:APP"}"#;
    let rules = vec![duplicate; vaeljs_module_policy::permissions::MAX_RULES_PER_LAYER + 1];
    let text = format!(
        r#"{{"name":"@a/b","permissions":{{"allow":[{}]}}}}"#,
        rules.join(",")
    );
    let error = Manifest::parse(&text).expect_err("duplicate entries still count toward cap");
    assert!(
        matches!(
            error,
            Error::InvalidField {
                field: "permissions",
                ..
            }
        ),
        "{error}"
    );

    // The combined allow + deny entry count is capped too.
    let allow = vec![duplicate; vaeljs_module_policy::permissions::MAX_RULES_PER_LAYER];
    let text = format!(
        r#"{{"name":"@a/b","permissions":{{"allow":[{}],"deny":[{}]}}}}"#,
        allow.join(","),
        duplicate
    );
    let error = Manifest::parse(&text).expect_err("allow plus deny over cap");
    assert!(
        matches!(
            error,
            Error::InvalidField {
                field: "permissions",
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn resolve_preserves_omitted_and_explicit_empty_allow_layers() {
    let omitted = Manifest::parse(
        r#"{"name":"@a/b","permissions":{"deny":[{"domain":"env","verbs":["read"],"target":"key:SECRET"}]}}"#,
    )
    .expect("valid");
    let resolved = omitted.permissions.resolve(Path::new("/work")).unwrap();
    assert!(resolved.allow.is_none());
    assert!(!resolved.deny.is_empty());

    let empty_allow =
        Manifest::parse(r#"{"name":"@a/b","permissions":{"allow":[]}}"#).expect("valid");
    let resolved = empty_allow.permissions.resolve(Path::new("/work")).unwrap();
    let allow = resolved.allow.expect("explicit empty allow preserved");
    assert!(allow.is_empty());
    assert!(resolved.deny.is_empty());

    let explicit_allow = Manifest::parse(
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":["read"],"target":"tree:./inputs"}]}}"#,
    )
    .expect("valid");
    let resolved = explicit_allow
        .permissions
        .resolve(Path::new("/work"))
        .unwrap();
    let allow = resolved.allow.expect("allow layer present");
    assert_eq!(allow.rule_count(), 1);
}

#[test]
fn resolve_accepts_verbatim_canonical_base() {
    // Windows `canonicalize` yields `\\?\C:\...` bases (discovery passes
    // exactly those as the declaring directory). Resolution must strip
    // the verbatim prefix instead of failing with `InvalidBase`, on any
    // host platform.
    let manifest = Manifest::parse(
        r#"{"name":"@a/b","permissions":{"allow":[{"domain":"fs","verbs":["read"],"target":"tree:./inputs"}]}}"#,
    )
    .expect("valid");
    let resolved = manifest
        .permissions
        .resolve(Path::new(r"\\?\C:\work\proj"))
        .expect("verbatim drive base resolves");
    let allow = resolved.allow.expect("allow layer present");
    assert_eq!(allow.rule_count(), 1);
    // A verbatim UNC base strips to `\\server\share\...` and stays
    // unsupported (UNC selectors are never accepted).
    assert_eq!(
        manifest
            .permissions
            .resolve(Path::new(r"\\?\UNC\server\share\proj"))
            .unwrap_err(),
        vaeljs_module_policy::permissions::PermissionError::InvalidBase
    );
}

#[test]
fn entry_discovery_cache_key_isolates_skip_permissions() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = canonical_temp_root(&temp).join("ws");
    let member = root.join("packages").join("a");
    std::fs::create_dir_all(&member).expect("member dir");
    std::fs::write(
        root.join(MANIFEST_FILE_NAME),
        r#"{"name":"@acme/root","workspaces":["packages/*"],"permissions":{"allow":[{"domain":"env","verbs":["read"],"target":"key:HOME"}]}}"#,
    )
    .expect("write root manifest");
    std::fs::write(member.join(MANIFEST_FILE_NAME), r#"{"name":"@acme/a"}"#)
        .expect("write member manifest");
    let entry_file = member.join("index.ts");
    std::fs::write(&entry_file, "export const x = 1;\n").expect("write entry");

    // A permissions-stripped discovery must not poison the cached
    // workspace snapshot for a later normal discovery on the same
    // `EntryDiscovery` instance.
    let mut discovery = EntryDiscovery::default();
    let stripped = discovery
        .for_entry_with_options(&member, &entry_file, true)
        .expect("stripped discovery");
    assert!(
        stripped.permissions.is_empty(),
        "skip_permissions=true strips permission layers"
    );
    let normal = discovery
        .for_entry_with_options(&member, &entry_file, false)
        .expect("normal discovery");
    assert_eq!(
        normal.permissions.len(),
        1,
        "skip_permissions=false after stripped discovery loads root permission layer"
    );

    // And the reverse order on a fresh instance: normal first, then
    // stripped still strips.
    let mut discovery = EntryDiscovery::default();
    let normal = discovery
        .for_entry_with_options(&member, &entry_file, false)
        .expect("normal discovery first");
    assert_eq!(normal.permissions.len(), 1);
    let stripped = discovery
        .for_entry_with_options(&member, &entry_file, true)
        .expect("stripped discovery second");
    assert!(stripped.permissions.is_empty());
    let normal_again = discovery
        .for_entry_with_options(&member, &entry_file, false)
        .expect("normal discovery again");
    assert_eq!(normal_again.permissions.len(), 1);
}
