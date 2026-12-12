use vaeljs_manifest::{Compat, CompatCapabilities, CompatError, Manifest, edit_string_member};

#[test]
fn compat_is_strict_and_surgical_edits_preserve_it() {
    for raw in [
        "null",
        "[]",
        "0",
        r#"{"nodeGlobals":null}"#,
        r#"{"nodeCompat":"false"}"#,
        r#"{"npmCjs":1}"#,
        r#"{"private-marker":true}"#,
        r#"{"nodeGlobals":true,"node\u0047lobals":false}"#,
    ] {
        let err = Manifest::parse(&format!(r#"{{"name":"@test/app","compat":{raw}}}"#))
            .unwrap_err()
            .to_string();
        assert!(!err.contains("private-marker"));
    }
    let empty = Manifest::parse(r#"{"name":"@test/app","compat":{}}"#).unwrap();
    assert_eq!(empty.compat, Compat::default());
    for (object, comments) in [
        (r#"{"nodeGlobals":false,"npmCjs":true}"#, false),
        (
            r#"{/* keep this */"nodeGlobals":false,"npmCjs":true,}"#,
            true,
        ),
    ] {
        let text = format!(r#"{{"name":"@test/app","compat":{object}}}"#);
        let edited =
            edit_string_member(&text, &["imports"], "dep", "npm:dep@1.0.0", comments).unwrap();
        assert!(edited.contains(object));
        let manifest = Manifest::parse(&edited).unwrap();
        assert_eq!(manifest.compat.node_globals, Some(false));
        assert_eq!(manifest.compat.node_compat, None);
        assert_eq!(manifest.compat.npm_cjs, Some(true));
        if !comments {
            serde_json::from_str::<serde_json::Value>(&edited).unwrap();
        }
    }
}

#[test]
fn compatibility_overrides_are_fieldwise_and_gated() {
    let available = CompatCapabilities {
        node_compat: true,
        npm_enabled: true,
    };
    let root = Compat {
        node_globals: Some(true),
        ..Compat::default()
    };
    let member = root.overlay(Compat {
        node_globals: Some(false),
        npm_cjs: Some(false),
        node_compat: None,
    });
    assert!(
        !member
            .resolve(Compat::default(), None, available)
            .unwrap()
            .node_globals
    );
    let effective = member
        .resolve(Compat::default(), Some(true), available)
        .unwrap();
    assert!(effective.node_globals);
    assert!(!effective.npm_cjs);
    let disabled = Compat {
        node_compat: Some(false),
        ..Compat::default()
    };
    let explicit = Compat {
        node_globals: Some(true),
        ..Compat::default()
    };
    assert_eq!(
        disabled.resolve(explicit, None, available),
        Err(CompatError::GlobalsWithoutCompat)
    );
    assert!(
        !disabled
            .resolve(Compat::default(), Some(true), available)
            .unwrap()
            .node_globals
    );
    assert_eq!(
        root.resolve(
            Compat::default(),
            None,
            CompatCapabilities {
                node_compat: false,
                ..available
            }
        ),
        Err(CompatError::GlobalsUnavailable)
    );
    assert!(
        !Compat::default()
            .resolve(
                Compat::default(),
                None,
                CompatCapabilities {
                    npm_enabled: false,
                    ..available
                }
            )
            .unwrap()
            .npm_cjs
    );
}
