//! Integration tests for manifest parsing and validation.
//!
//! These tests use only the public crate surface. They exercise the behaviour a
//! caller depends on: which documents are accepted, which fields are rejected,
//! and how import entries are normalized and ordered.

use vaeljs_manifest::DbDriver;
use vaeljs_manifest::DbTlsMode;
use vaeljs_manifest::Error;
use vaeljs_manifest::ExportKey;
use vaeljs_manifest::Exports;
use vaeljs_manifest::MAX_MANIFEST_BYTES;
use vaeljs_manifest::Manifest;
use vaeljs_manifest::SpecifierKind;
use vaeljs_manifest::Support;
use vaeljs_manifest::read_regular_utf8;

#[test]
fn parses_every_documented_field() {
    let manifest = Manifest::parse(
        r#"
        {
            // A line comment.
            "name": "@scope/pkg",
            "version": "1.2.3",
            "description": "A package.",
            "authors": ["Ada", "Grace"],
            "exports": {
                ".": "./mod.ts",
                "./test": "./test.js",
            },
            "include": ["src/**/*.ts"],
            "exclude": ["**/*.test.ts"],
            "imports": {
                "std": "jsr:@scope/std@1.2.3",
                "local": "./vendor/mod.ts",
                "remote": "https://example.com/mod.ts",
                "gh": "gh:owner/repo/src/mod.ts/@v1.2.3",
                "node": "node:fs/promises",
            },
            "workspaces": ["packages/*"],
        }
        "#,
    )
    .expect("valid manifest");

    assert_eq!(manifest.name.as_str(), "@scope/pkg");
    assert_eq!(manifest.name.scope(), "scope");
    assert_eq!(manifest.name.name(), "pkg");
    assert_eq!(
        manifest.version.as_ref().map(ToString::to_string),
        Some("1.2.3".to_owned())
    );
    assert_eq!(manifest.description.as_deref(), Some("A package."));
    assert_eq!(manifest.authors, ["Ada", "Grace"]);
    assert_eq!(manifest.include[0].as_str(), "src/**/*.ts");
    assert_eq!(manifest.exclude[0].as_str(), "**/*.test.ts");
    assert_eq!(manifest.workspaces[0].as_str(), "packages/*");
    assert_eq!(manifest.imports.len(), 5);

    let Exports::Map(exports) = manifest.exports.expect("exports") else {
        panic!("expected a keyed export map");
    };
    assert_eq!(
        exports
            .get(&ExportKey::parse(".").expect("valid key"))
            .expect("root target")
            .as_str(),
        "./mod.ts"
    );
    assert_eq!(
        exports
            .get(&ExportKey::parse("./test").expect("valid key"))
            .expect("test target")
            .as_str(),
        "./test.js"
    );

    let keys: Vec<_> = manifest.imports.iter().map(|(key, _)| key).collect();
    assert_eq!(keys, ["gh", "local", "node", "remote", "std"]);
    assert_eq!(
        manifest.imports.get("std").expect("std").kind(),
        SpecifierKind::Jsr
    );
    assert_eq!(
        manifest.imports.get("local").expect("local").support(),
        Support::NormalizedOnly
    );
    assert_eq!(
        manifest.imports.get("gh").expect("gh").support(),
        Support::NormalizedOnly
    );
    assert_eq!(
        manifest
            .imports
            .first_not_loadable()
            .map(|(key, support)| (key, matches!(support, Support::Unsupported(_)))),
        Some(("gh", false))
    );
}

#[test]
fn the_readiness_guard_includes_normalized_only_entries() {
    let manifest = Manifest::parse(r#"{"name":"@a/b","imports":{"local":"./mod.ts"}}"#)
        .expect("valid manifest");
    assert_eq!(
        manifest.imports.first_not_loadable(),
        Some(("local", Support::NormalizedOnly))
    );

    let empty = Manifest::parse(r#"{"name":"@a/b"}"#).expect("valid manifest");
    assert_eq!(empty.imports.first_not_loadable(), None);
}

#[test]
fn accepts_a_single_string_export() {
    let manifest = Manifest::parse(r#"{"name":"@scope/pkg","exports":"./mod.ts"}"#).expect("valid");
    let Exports::Single(target) = manifest.exports.expect("exports") else {
        panic!("expected a single target");
    };
    assert_eq!(target.as_str(), "./mod.ts");
}

#[test]
fn accepts_vjs_and_vts_in_exports_and_imports() {
    let manifest = Manifest::parse(
        r#"{
            "name": "@scope/pkg",
            "exports": {
                ".": "./mod.vts",
                "./js": "./mod.vjs"
            },
            "imports": {
                "entry-ts": "./mod.vts",
                "entry-js": "./mod.vjs"
            }
        }"#,
    )
    .expect("valid .vjs/.vts manifest");
    let Exports::Map(map) = manifest.exports.expect("exports") else {
        panic!("expected exports map");
    };
    assert_eq!(
        map.get(&ExportKey::parse(".").unwrap()).unwrap().as_str(),
        "./mod.vts"
    );
    assert_eq!(
        map.get(&ExportKey::parse("./js").unwrap())
            .unwrap()
            .as_str(),
        "./mod.vjs"
    );
    assert_eq!(
        manifest
            .imports
            .get("entry-ts")
            .map(|e| e.canonical())
            .as_deref(),
        Some("./mod.vts")
    );
    assert_eq!(
        manifest
            .imports
            .get("entry-js")
            .map(|e| e.canonical())
            .as_deref(),
        Some("./mod.vjs")
    );
}

#[test]
fn accepts_an_empty_optional_configuration() {
    let manifest = Manifest::parse(r#"{"name":"@scope/pkg"}"#).expect("valid");
    assert!(manifest.version.is_none());
    assert!(manifest.description.is_none());
    assert!(manifest.authors.is_empty());
    assert!(manifest.exports.is_none());
    assert!(manifest.include.is_empty());
    assert!(manifest.exclude.is_empty());
    assert!(manifest.imports.is_empty());
    assert!(manifest.workspaces.is_empty());
    assert!(manifest.tasks.is_empty());
}

#[test]
fn requires_a_name() {
    let error = Manifest::parse(r#"{"description":"no name"}"#).expect_err("missing name");
    assert!(matches!(error, Error::MissingField { field: "name" }));
}

#[test]
fn rejects_unscoped_and_malformed_names() {
    for name in [
        "pkg",
        "@pkg",
        "@Scope/pkg",
        "@scope/Pkg",
        "@scope/pkg/extra",
        "@/pkg",
        "@scope/",
    ] {
        let text = format!(r#"{{"name":"{name}"}}"#);
        let error = Manifest::parse(&text).expect_err(name);
        assert!(
            matches!(error, Error::InvalidField { field: "name", .. }),
            "{name}: {error}"
        );
    }
}

#[test]
fn rejects_a_version_range() {
    let error = Manifest::parse(r#"{"name":"@scope/pkg","version":"^1.2.3"}"#).expect_err("range");
    assert!(
        matches!(
            error,
            Error::InvalidField {
                field: "version",
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn rejects_unknown_and_reserved_fields() {
    let unknown = Manifest::parse(r#"{"name":"@scope/pkg","secret-key-123":true}"#)
        .expect_err("unknown field");
    assert!(matches!(unknown, Error::UnknownField { .. }));
    assert!(!unknown.to_string().contains("secret-key-123"), "{unknown}");

    for (expected_field, text) in [
        ("node", r#"{"name":"@scope/pkg","node":true}"#),
        ("workspace", r#"{"name":"@scope/pkg","workspace":[]}"#),
        ("type", r#"{"name":"@scope/pkg","type":"module"}"#),
        ("importMap", r#"{"name":"@scope/pkg","importMap":{}}"#),
    ] {
        let error = Manifest::parse(text).expect_err(expected_field);
        assert!(
            matches!(
                error,
                Error::UnsupportedField { field: actual, .. } if actual == expected_field
            ),
            "{expected_field}: {error}"
        );
    }
}

#[test]
fn unknown_field_reports_a_multiline_key_position_without_key_or_value() {
    let text =
        "{\n  \"name\": \"@a/b\",\n  // a comment\n  \"secret-key-123\": \"secret-value-456\"\n}\n";
    let error = Manifest::parse(text).expect_err("unknown field");
    let message = error.to_string();
    match error {
        Error::UnknownField { line, column } => {
            assert_eq!(line, 4);
            assert_eq!(column, 3);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(!message.contains("secret-key-123"), "{message}");
    assert!(!message.contains("secret-value-456"), "{message}");
}

#[test]
fn unknown_field_reports_a_byte_column_after_unicode() {
    let text = r#"{"name":"@a/b","description":"説明","秘密":"秘密の値"}"#;
    let error = Manifest::parse(text).expect_err("unknown field");
    let message = error.to_string();
    match error {
        Error::UnknownField { line, column } => {
            assert_eq!(line, 1);
            assert_eq!(column, 39);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(!message.contains("秘密"), "{message}");
    assert!(!message.contains("秘密の値"), "{message}");
}

#[test]
fn unknown_field_position_includes_a_first_line_bom() {
    let text = "\u{feff}{\"name\":\"@a/b\",\"秘密\":true}";
    let error = Manifest::parse(text).expect_err("unknown field");
    let message = error.to_string();
    match error {
        Error::UnknownField { line, column } => {
            assert_eq!(line, 1);
            assert_eq!(column, 19);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(!message.contains("秘密"), "{message}");
}

#[test]
fn unknown_field_position_after_a_bom_on_a_later_line() {
    let text = "\u{feff}{\n  \"name\": \"@a/b\",\n  \"秘密\": true\n}";
    let error = Manifest::parse(text).expect_err("unknown field");
    let message = error.to_string();
    match error {
        Error::UnknownField { line, column } => {
            assert_eq!(line, 3);
            assert_eq!(column, 3);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(!message.contains("秘密"), "{message}");
}

#[test]
fn rejects_duplicate_keys_and_invalid_types() {
    let duplicate = Manifest::parse(r#"{"name":"@a/b","name":"@c/d"}"#).expect_err("duplicate");
    assert!(matches!(duplicate, Error::DuplicateKey { .. }));

    for text in [
        r#"{"name":42}"#,
        r#"{"name":"@a/b","description":42}"#,
        r#"{"name":"@a/b","authors":"Ada"}"#,
        r#"{"name":"@a/b","exports":42}"#,
        r#"{"name":"@a/b","imports":[]}"#,
        r#"{"name":"@a/b","workspaces":"packages/*"}"#,
        r#"{"name":"@a/b","version":null}"#,
    ] {
        let error = Manifest::parse(text).expect_err(text);
        assert!(
            matches!(
                error,
                Error::InvalidField { .. } | Error::UnsupportedField { .. }
            ),
            "{text}: {error}"
        );
    }
}

#[test]
fn rejects_unsupported_export_targets() {
    for (target, expected) in [
        ("./mod.tsx", "JSX"),
        ("./mod.jsx", "JSX"),
        ("./mod.cjs", ".cjs"),
        ("./mod.cts", "CommonJS"),
        ("./mod.json", "JSON"),
        ("./mod.wasm", "WebAssembly"),
        ("./mod.d.ts", "declaration"),
        ("./types.d.vts", "declaration"),
        ("../mod.ts", "start with `./`"),
        ("/mod.ts", "start with `./`"),
        ("./mod", "must end in"),
        ("./*.ts", "wildcard"),
    ] {
        let text = format!(r#"{{"name":"@a/b","exports":"{target}"}}"#);
        let error = Manifest::parse(&text).expect_err(target);
        assert!(error.to_string().contains(expected), "{target}: {error}");
    }
}

#[test]
fn rejects_unsupported_export_keys_and_shapes() {
    for text in [
        r#"{"name":"@a/b","exports":{"foo":"./mod.ts"}}"#,
        r#"{"name":"@a/b","exports":{"./a/../b":"./mod.ts"}}"#,
        r#"{"name":"@a/b","exports":{"./*":"./mod.ts"}}"#,
        r#"{"name":"@a/b","exports":{".":{"import":"./mod.ts"}}}"#,
        r#"{"name":"@a/b","exports":{".":null}}"#,
        r#"{"name":"@a/b","exports":{}}"#,
    ] {
        let error = Manifest::parse(text).expect_err(text);
        assert!(
            matches!(
                error,
                Error::InvalidField { .. } | Error::UnsupportedField { .. }
            ),
            "{text}: {error}"
        );
    }
}

#[test]
fn rejects_unportable_and_negated_patterns() {
    for (field, pattern) in [
        ("include", "/src/**/*.ts"),
        ("include", "../src/**/*.ts"),
        ("include", "src\\\\**\\\\*.ts"),
        ("include", "!src/**/*.ts"),
        ("include", "src//mod.ts"),
        ("exclude", "./src/../mod.ts"),
        ("workspaces", "C:/work/packages/*"),
        ("workspaces", "packages/"),
    ] {
        let text = format!(r#"{{"name":"@a/b","{field}":["{pattern}"]}}"#);
        let error = Manifest::parse(&text).expect_err(pattern);
        assert!(
            matches!(
                error,
                Error::InvalidField { .. } | Error::UnsupportedField { .. }
            ),
            "{field} {pattern}: {error}"
        );
    }
}

#[test]
fn rejects_bare_and_insecure_import_targets() {
    for (target, expected) in [
        ("react", "relative path"),
        ("http://example.com/mod.ts", "only https:"),
        ("data:text/javascript,0", "data: and blob:"),
        ("blob:https://example.com/x", "data: and blob:"),
        ("git:owner/repo", "only https:,"),
    ] {
        let text = format!(r#"{{"name":"@a/b","imports":{{"x":"{target}"}}}}"#);
        let error = Manifest::parse(&text).expect_err(target);
        assert!(error.to_string().contains(expected), "{target}: {error}");
    }
}

#[test]
fn unsupported_transport_errors_do_not_echo_the_scheme() {
    let text = r#"{"name":"@a/b","imports":{"x":"secret-scheme-token:opaque"}}"#;
    let error = Manifest::parse(text).expect_err("unknown scheme");
    assert!(matches!(error, Error::UnsupportedTransport { .. }));
    assert!(
        !error.to_string().contains("secret-scheme-token"),
        "{error}"
    );
}

#[test]
fn rejects_empty_or_whitespace_import_keys() {
    for key in ["", " ", "a b"] {
        let text = format!(r#"{{"name":"@a/b","imports":{{"{key}":"./mod.ts"}}}}"#);
        let error = Manifest::parse(&text).expect_err(key);
        assert!(
            matches!(
                error,
                Error::InvalidField {
                    field: "imports",
                    ..
                }
            ),
            "{key}: {error}"
        );
    }
}

#[test]
fn reads_a_manifest_from_an_explicit_path() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("vael.jsonc");
    std::fs::write(&path, r#"{"name":"@scope/pkg","exports":"./mod.ts"}"#).expect("write manifest");

    let manifest = Manifest::from_path(&path).expect("read manifest");
    assert_eq!(manifest.name.as_str(), "@scope/pkg");
}

#[test]
fn missing_file_is_an_io_error_without_echoing_the_path() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("secret-internal-name.jsonc");
    let error = Manifest::from_path(&path).expect_err("missing file");
    assert!(matches!(error, Error::Io { .. }));
    assert!(
        !error.to_string().contains("secret-internal-name"),
        "{error}"
    );
}

#[test]
fn accepts_a_manifest_of_exactly_the_size_limit() {
    let mut text = String::from(r#"{"name":"@a/b"}"#);
    text.push_str(&" ".repeat(MAX_MANIFEST_BYTES - text.len()));
    assert_eq!(text.len(), MAX_MANIFEST_BYTES);
    let manifest = Manifest::parse(&text).expect("exact limit");
    assert_eq!(manifest.name.as_str(), "@a/b");
}

#[test]
fn rejects_a_manifest_one_byte_over_the_size_limit() {
    let mut text = String::from(r#"{"name":"@a/b"}"#);
    text.push_str(&" ".repeat(MAX_MANIFEST_BYTES + 1 - text.len()));
    let error = Manifest::parse(&text).expect_err("over limit");
    assert!(matches!(
        error,
        Error::ManifestTooLarge { limit } if limit == MAX_MANIFEST_BYTES
    ));
}

#[test]
fn from_path_accepts_exactly_the_size_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("vael.jsonc");
    let mut text = String::from(r#"{"name":"@a/b"}"#);
    text.push_str(&" ".repeat(MAX_MANIFEST_BYTES - text.len()));
    std::fs::write(&path, text).expect("write manifest");
    let manifest = Manifest::from_path(&path).expect("exact limit");
    assert_eq!(manifest.name.as_str(), "@a/b");
}

#[test]
fn read_regular_utf8_saturates_usize_max_and_omits_manifest_wording() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("package.json");
    std::fs::write(&path, "{\"ok\":true}\n").expect("write");

    let text = read_regular_utf8(&path, usize::MAX).expect("usize::MAX does not wrap the cap");
    assert_eq!(text, "{\"ok\":true}\n");

    let over = read_regular_utf8(&path, 1).expect_err("over the caller limit");
    assert_eq!(over.kind(), std::io::ErrorKind::FileTooLarge);
    let message = over.to_string();
    assert!(message.contains("1-byte"), "{message}");
    assert!(
        !message.to_ascii_lowercase().contains("manifest"),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn read_regular_utf8_rejects_a_symlink_without_manifest_wording() {
    let directory = tempfile::tempdir().expect("tempdir");
    let real = directory.path().join("real.json");
    let link = directory.path().join("package.json");
    std::fs::write(&real, "{}\n").expect("write");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");

    let error = read_regular_utf8(&link, 64).expect_err("symlink");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    let message = error.to_string();
    assert!(message.contains("not a regular file"), "{message}");
    assert!(
        !message.to_ascii_lowercase().contains("manifest"),
        "{message}"
    );
}

#[test]
fn from_path_rejects_a_file_one_byte_over_the_size_limit() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("vael.jsonc");
    let mut text = String::from(r#"{"name":"@a/b"}"#);
    text.push_str(&" ".repeat(MAX_MANIFEST_BYTES + 1 - text.len()));
    std::fs::write(&path, text).expect("write manifest");
    let error = Manifest::from_path(&path).expect_err("over limit");
    assert!(matches!(
        error,
        Error::ManifestTooLarge { limit } if limit == MAX_MANIFEST_BYTES
    ));
}

#[test]
fn parsing_is_deterministic_and_repeatable() {
    let text = r#"{
        "name": "@scope/pkg",
        "imports": {"z": "./z.ts", "a": "./a.ts"},
        "exports": {"./z": "./z.ts", ".": "./mod.ts"}
    }"#;
    let first = Manifest::parse(text).expect("first parse");
    let second = Manifest::parse(text).expect("second parse");
    assert_eq!(first, second);
    let keys: Vec<_> = first.imports.iter().map(|(key, _)| key).collect();
    assert_eq!(keys, ["a", "z"]);
}

#[test]
fn parses_full_db_section() {
    let manifest = Manifest::parse(
        r#"{
            "name": "@scope/service",
            "db": {
                "driver": "postgres",
                "host": "127.0.0.1",
                "port": 5432,
                "database": "app_dev",
                "user": "app",
                "passwordEnv": "PGPASSWORD",
                "tls": true,
                "tlsMode": "verifyFull",
                "caFile": "./certs/ca.pem",
                "migrationsDir": "./migrations",
                "table": "_vael_migrations",
                "schema": "public",
                "module": "billing",
                "managedObjects": ["users", "public.orders"],
                "lockTimeoutMs": 15000,
                "baselineVersion": 2,
                "bindings": {
                    "app_schema": "billing",
                    "audit_table": "audit_log"
                }
            }
        }"#,
    )
    .expect("valid db manifest");

    let db = manifest.db.expect("db block");
    assert_eq!(db.driver, Some(DbDriver::Postgres));
    assert_eq!(db.host.as_deref(), Some("127.0.0.1"));
    assert_eq!(db.port, Some(5432));
    assert_eq!(db.database.as_deref(), Some("app_dev"));
    assert_eq!(db.user.as_deref(), Some("app"));
    assert_eq!(db.password_env.as_deref(), Some("PGPASSWORD"));
    assert_eq!(db.tls, Some(true));
    assert_eq!(db.tls_mode, Some(DbTlsMode::VerifyFull));
    assert_eq!(db.ca_file.as_deref(), Some("./certs/ca.pem"));
    assert_eq!(db.migrations_dir.as_deref(), Some("./migrations"));
    assert_eq!(db.table.as_deref(), Some("_vael_migrations"));
    assert_eq!(db.schema.as_deref(), Some("public"));
    assert_eq!(db.module.as_deref(), Some("billing"));
    assert_eq!(db.managed_objects, ["users", "public.orders"]);
    assert_eq!(db.lock_timeout_ms, Some(15_000));
    assert_eq!(db.baseline_version, Some(2));
    assert_eq!(
        db.bindings.get("app_schema").map(String::as_str),
        Some("billing")
    );
}

#[test]
fn db_section_rejects_secrets_with_secret_in_manifest_error() {
    let pw = Manifest::parse(
        r#"{"name":"@scope/app","db":{"driver":"postgres","password":"hunter2-secret-value"}}"#,
    )
    .expect_err("password key must fail");
    assert!(
        matches!(pw, Error::SecretInManifest { field: "password" }),
        "{pw}"
    );
    assert!(!pw.to_string().contains("hunter2-secret-value"));

    let url_key = Manifest::parse(
        r#"{"name":"@scope/app","db":{"url":"postgres://app:hunter2@localhost:5432/db"}}"#,
    )
    .expect_err("url key must fail");
    assert!(
        matches!(url_key, Error::SecretInManifest { field: "url" }),
        "{url_key}"
    );
    assert!(!url_key.to_string().contains("hunter2"));

    let url_without_pw =
        Manifest::parse(r#"{"name":"@scope/app","db":{"url":"postgres://localhost:5432/db"}}"#)
            .expect_err("any url key must fail");
    assert!(
        matches!(url_without_pw, Error::SecretInManifest { field: "url" }),
        "{url_without_pw}"
    );

    let embedded_cred = Manifest::parse(
        r#"{"name":"@scope/app","db":{"database":"postgres://user:supersecret@db.internal/prod"}}"#,
    )
    .expect_err("credential-bearing URI in db value must fail");
    assert!(
        matches!(embedded_cred, Error::SecretInManifest { field: "database" }),
        "{embedded_cred}"
    );
    assert!(!embedded_cred.to_string().contains("supersecret"));

    let scheme_user_at = Manifest::parse(
        r#"{"name":"@scope/app","db":{"host":"postgres://admin_user@db.internal/prod"}}"#,
    )
    .expect_err("scheme://user@ must fail");
    assert!(
        matches!(scheme_user_at, Error::SecretInManifest { field: "host" }),
        "{scheme_user_at}"
    );

    let bare_user_pass_at = Manifest::parse(
        r#"{"name":"@scope/app","db":{"caFile":"alice:secret_tok@db.internal/ca.pem"}}"#,
    )
    .expect_err("user:pass@ without scheme must fail");
    assert!(
        matches!(
            bare_user_pass_at,
            Error::SecretInManifest { field: "caFile" }
        ),
        "{bare_user_pass_at}"
    );
    assert!(!bare_user_pass_at.to_string().contains("secret_tok"));
}

#[test]
fn db_section_rejects_unknown_keys_and_invalid_values() {
    for bad in [
        r#"{"name":"@scope/app","db":"postgres"}"#,
        r#"{"name":"@scope/app","db":{"unknownField":1}}"#,
        r#"{"name":"@scope/app","db":{"driver":"oracle"}}"#,
        r#"{"name":"@scope/app","db":{"port":0}}"#,
        r#"{"name":"@scope/app","db":{"port":70000}}"#,
        r#"{"name":"@scope/app","db":{"passwordEnv":"BAD=ENV"}}"#,
        r#"{"name":"@scope/app","db":{"passwordEnv":"123BAD"}}"#,
        r#"{"name":"@scope/app","db":{"tls":false,"tlsMode":"verifyFull"}}"#,
        r#"{"name":"@scope/app","db":{"tls":true,"tlsMode":"plaintext"}}"#,
        r#"{"name":"@scope/app","db":{"tls":false,"caFile":"./ca.pem"}}"#,
        r#"{"name":"@scope/app","db":{"tlsMode":"insecure","caFile":"./ca.pem"}}"#,
        r#"{"name":"@scope/app","db":{"table":"BadTable"}}"#,
        r#"{"name":"@scope/app","db":{"schema":"bad-schema"}}"#,
        r#"{"name":"@scope/app","db":{"lockTimeoutMs":0}}"#,
        r#"{"name":"@scope/app","db":{"baselineVersion":0}}"#,
        r#"{"name":"@scope/app","db":{"baselineVersion":"2"}}"#,
        r#"{"name":"@scope/app","db":{"managedObjects":["a.b.c"]}}"#,
        r#"{"name":"@scope/app","db":{"bindings":{"a":"same","b":"same"}}}"#,
        r#"{"name":"@scope/app","db":{"bindings":{"a":"InvalidIdent"}}}"#,
    ] {
        let err = Manifest::parse(bad).expect_err(bad);
        assert!(
            matches!(err, Error::InvalidField { field: "db", .. }),
            "{bad}: {err}"
        );
    }
}
