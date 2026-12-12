use vaeljs_npm::{LifecycleArgs, LifecyclePolicy};

// RFC 8032 test vector 1 public key.
const KEY: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

#[test]
fn lifecycle_grammar_is_explicit_bounded_and_does_not_consume_operands() {
    assert_eq!(
        LifecycleArgs::default().finish().unwrap(),
        LifecyclePolicy::default()
    );
    for selection in [
        "--allow-scripts",
        "--allow-scripts=a @org/b@1.2.3-rc.1+build",
        "--allow-scripts=a,b",
    ] {
        let mut args = LifecycleArgs::default();
        assert!(args.push(selection).unwrap());
        assert!(!args.push("a").unwrap());
        assert!(args.push(&format!("--script-key={KEY}")).unwrap());
        assert_ne!(args.finish().unwrap(), LifecyclePolicy::default());
    }
    for value in [
        "",
        " ",
        "a,",
        "a,,b",
        "a a",
        "a,a",
        "a@latest",
        "a@^1.0.0",
        "a@1.0",
        "a@v1.0.0",
        "a@1.0.0/sub",
        "@org/a/sub",
        "a@*",
        "npm:a",
    ] {
        assert!(
            LifecycleArgs::default()
                .push(&format!("--allow-scripts={value}"))
                .is_err(),
            "{value:?}"
        );
    }
    let too_many = (0..129)
        .map(|i| format!("p{i}"))
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        LifecycleArgs::default()
            .push(&format!("--allow-scripts={too_many}"))
            .is_err()
    );
    assert!(
        LifecycleArgs::default()
            .push(&format!("--allow-scripts={}", "a".repeat(4097)))
            .is_err()
    );
    let mut deny = LifecycleArgs::default();
    assert!(deny.push("--deny-lifecycle-scripts").unwrap());
    assert!(deny.push("--deny-lifecycle-scripts").is_err());
    assert!(deny.push("--allow-scripts").is_err());
    assert!(
        LifecycleArgs::default()
            .push("--deny-lifecycle-scripts=false")
            .is_err()
    );
    let mut allow = LifecycleArgs::default();
    assert!(allow.push("--allow-scripts").unwrap());
    assert!(allow.finish().is_err());
    let mut key_only = LifecycleArgs::default();
    assert!(key_only.push(&format!("--script-key={KEY}")).unwrap());
    assert!(key_only.finish().is_err());
    for key in [KEY.to_uppercase(), "0".repeat(64), "private-marker".into()] {
        let error = LifecycleArgs::default()
            .push(&format!("--script-key={key}"))
            .unwrap_err();
        assert!(!error.contains(&key));
    }
}
