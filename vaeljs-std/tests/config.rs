//! Integration tests for the `vaeljs-std` config core.

#![cfg(feature = "config")]

use vaeljs_std::config::{enabled_providers, load_from_json};

#[test]
fn map_merge_and_explain_layers() {
    let req = r#"{"sources":[{"kind":"map","name":"a","data":{"x":1}},{"kind":"map","name":"b","data":{"x":2}}]}"#;
    let out = load_from_json(req).expect("loads");
    // Structured-node wire protocol: the root is a map node whose value is
    // [key, node] pairs; integers are exact decimal strings.
    assert_eq!(out["value"]["kind"], "map");
    let x = out["value"]["value"]
        .as_array()
        .expect("map entries")
        .iter()
        .find(|pair| pair[0] == "x")
        .expect("x entry");
    assert_eq!(x[1]["kind"], "int");
    assert_eq!(x[1]["value"], "2");
    assert_eq!(x[1]["origin"], "b");
    assert_eq!(out["layers"][1]["name"], "b");
}

#[test]
fn disabled_provider_names_feature() {
    #[cfg(not(feature = "config-toml"))]
    {
        let req = r#"{"sources":[{"kind":"toml","name":"t","path":"/tmp/x.toml"}]}"#;
        let e = load_from_json(req).expect_err("disabled");
        assert_eq!(e.code, "VAEL_CONFIG_PROVIDER_DISABLED");
        assert!(e.message.contains("config-toml"), "{}", e.message);
    }
    let _ = enabled_providers();
}

#[cfg(feature = "config-keepass")]
#[test]
fn keepass_missing_required_fails() {
    let req = r#"{"sources":[{"kind":"keepass","name":"k","path":"/nonexistent-vael/v.kdbx","password":"pw"}]}"#;
    assert!(load_from_json(req).is_err());
}
