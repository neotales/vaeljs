use super::*;
use serde_json::json;

#[test]
fn detached_json_requires_objects_and_unique_known_fields() {
    let digest = sha256_hex(b"");
    let sig = STANDARD.encode([0; 64]);
    let entry = json!({
        "instance": "pkg@1.0.0~0", "hook": "install",
        "expiresAt": "2099-01-01T00:00:00Z", "signature": sig,
    });
    let envelope =
        |entries| format!(r#"{{"version":1,"lockSha256":"{digest}","entries":[{entries}]}}"#);
    let parse = |text: &str| Attestations::parse(text.as_bytes(), b"", OffsetDateTime::UNIX_EPOCH);
    assert!(parse(&envelope(entry.to_string())).is_ok());
    let mut extra = entry.clone();
    extra["executor"] = json!("sh");
    let duplicate = entry.to_string().replace(
        r#""hook":"install""#,
        r#""hook":"install","h\u006fok":"install""#,
    );
    for invalid in [
        json!([1, digest, [entry]]).to_string(),
        envelope(json!(["pkg@1.0.0~0", "install", "2099-01-01T00:00:00Z", sig]).to_string()),
        format!(r#"{{"version":1,"versi\u006fn":1,"lockSha256":"{digest}","entries":[]}}"#),
        format!(r#"{{"version":1,"lockSha256":"{digest}","entries":[],"extra":true}}"#),
        envelope(duplicate),
        envelope(extra.to_string()),
    ] {
        assert!(parse(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn sidecar_entry_limit_is_inclusive_and_checked_by_the_decoder() {
    let digest = sha256_hex(b"");
    let signature = STANDARD.encode([0; 64]);
    let entries: Vec<_> = (0..=MAX_ENTRIES)
        .map(|i| {
            json!({
                "instance": format!("pkg-{i}@1.0.0~0"), "hook":"install",
                "expiresAt":"2099-01-01T00:00:00Z", "signature":signature,
            })
        })
        .collect();
    let envelope =
        |count| json!({"version":1,"lockSha256":digest,"entries":&entries[..count]}).to_string();
    let valid = envelope(MAX_ENTRIES);
    assert_eq!(
        serde_json::from_str::<Envelope>(&valid)
            .unwrap()
            .entries
            .len(),
        MAX_ENTRIES
    );
    assert!(Attestations::parse(valid.as_bytes(), b"", OffsetDateTime::UNIX_EPOCH).is_ok());
    let error = serde_json::from_str::<Envelope>(&envelope(MAX_ENTRIES + 1))
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("too many lifecycle attestations")
    );
}

#[test]
fn verifies_fixed_ed25519_payload_and_signature() {
    // Independently signed with OpenSSL using the public RFC 8032 test seed.
    const KEY: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const SIG: &str =
        "OzbK3mXGGI3tiCFCOieRFrb8Q2CCAlL+IrIPP2B6x4YKz8BSzvpok8q82kc/dVAPpOPeREscqMzhoYhEyenyBA==";
    const SRI: &str = "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==";
    let key = VerifyingKey::from_bytes(&decode_hex(KEY).unwrap()).unwrap();
    let signature = Signature::from_bytes(&STANDARD.decode(SIG).unwrap().try_into().unwrap());
    key.verify_strict(
        include_bytes!("../../tests/fixtures/lifecycle-attestation-v1.txt"),
        &signature,
    )
    .unwrap();
    let pkg_json = PackageJson::parse_str(
        r#"{"name":"scripted","version":"1.2.3","scripts":{"install":":"}}"#,
    )
    .unwrap();
    let pkg = ResolvedNpmPackage {
        instance_id: "scripted@1.2.3~0".into(),
        name: crate::PackageName::parse("scripted").unwrap(),
        version: "1.2.3".into(),
        ctx: "0".into(),
        registry_host: "registry.example.test".into(),
        registry_origin: "https://registry.example.test".into(),
        tarball_url: String::new(),
        integrity: SRI.into(),
        tree_sha256: "0".repeat(64),
        tree: PackageTree {
            version: 1,
            integrity: SRI.into(),
            files: BTreeMap::new(),
            skipped_native: Vec::new(),
            has_binding_gyp: false,
            tree_sha256: "0".repeat(64),
        },
        script_audit: pkg_json.build_script_audit("scripted", "1.2.3", false, Vec::new()),
        package_json: pkg_json,
        dependencies: BTreeMap::new(),
        optional_dependencies: BTreeMap::new(),
        peer_dependencies: BTreeMap::new(),
    };
    let wire = json!({"version":1,"lockSha256":sha256_hex(b""),"entries":[{
        "instance":pkg.instance_id, "hook":"install", "expiresAt":"2099-01-01T00:00:00Z",
        "signature":SIG,
    }]})
    .to_string();
    let now = OffsetDateTime::UNIX_EPOCH;
    let attestations = Attestations::parse(wire.as_bytes(), b"", now).unwrap();
    attestations
        .verify_hook(&pkg, "install", ":", &key, now)
        .unwrap();
    assert!(
        attestations
            .verify_hook(&pkg, "install", ": ", &key, now)
            .is_err()
    );
}
