use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use tempfile::tempdir;
#[cfg(feature = "sqlite")]
use vaeljs_dbapi::Db;
#[cfg(feature = "sqlite")]
use vaeljs_dbapi::migrate::{
    DownOptions, FlattenBaseline, FlattenOptions, PlanDirection, PlanOptions, ReconcileOutcome,
    UpOptions, down, flatten, plan, reconcile, up,
};
use vaeljs_dbapi::migrate::{
    LoadOptions, MAX_MIGRATION_FILE_BYTES, MAX_MIGRATION_FILES, MigrateErrorCode, MigrateOptions,
    MigrationFormat, MigrationSource, MigrationTarget, ScaffoldOptions, load_migrations_dir,
    scaffold_migration, status, verify,
};
use vaeljs_dbapi::{DbConfig, Driver, ErrorKind, ProviderErrorKind, TlsMode, parse_dsn};

fn write_file(path: &Path, content: &str) {
    fs::write(path, content).expect("write test migration file");
}

#[test]
fn parse_dsn_accepts_all_five_schemes_and_options() {
    let sq_mem = parse_dsn("sqlite::memory:").expect("sqlite memory");
    assert_eq!(sq_mem.driver(), Driver::Sqlite);
    assert_eq!(sq_mem.sqlite_options().unwrap().max_connections(), 1);

    let sq_file = parse_dsn("sqlite:///tmp/vael_app.db?busy_timeout_ms=2500&max_connections=3")
        .expect("sqlite file");
    assert_eq!(sq_file.driver(), Driver::Sqlite);
    assert_eq!(
        sq_file.sqlite_options().unwrap().database().to_str(),
        Some("/tmp/vael_app.db")
    );
    assert_eq!(
        sq_file.sqlite_options().unwrap().busy_timeout().as_millis(),
        2_500
    );
    assert_eq!(sq_file.sqlite_options().unwrap().max_connections(), 3);

    let pg = parse_dsn(
        "postgresql://app%20user:s3cr%40t@[::1]:5433/billing?sslmode=verify-full&caFile=/etc/ssl/ca.pem&maxConnections=12&connectTimeoutMs=8000",
    )
    .expect("postgres dsn");
    assert_eq!(pg.driver(), Driver::Postgres);
    let pg_net = pg.network_options().unwrap();
    assert_eq!(pg_net.host(), "::1");
    assert_eq!(pg_net.port(), 5433);
    assert_eq!(pg_net.user(), "app user");
    assert_eq!(pg_net.database(), "billing");
    assert!(pg_net.has_password());
    assert_eq!(pg_net.tls_mode(), TlsMode::VerifyFull);
    assert_eq!(
        pg_net.ca_file().and_then(|p| p.to_str()),
        Some("/etc/ssl/ca.pem")
    );
    assert_eq!(pg_net.max_connections(), 12);
    assert_eq!(pg_net.connect_timeout().as_millis(), 8_000);

    let my = parse_dsn("mysql://root:pw123@db.internal/app?tls=false").expect("mysql dsn");
    assert_eq!(my.driver(), Driver::MySql);
    assert_eq!(my.network_options().unwrap().port(), 3_306);
    assert_eq!(my.network_options().unwrap().tls_mode(), TlsMode::Plaintext);

    let md = parse_dsn("mariadb://maria:secret@127.0.0.1:3307/shop?tlsMode=insecure")
        .expect("mariadb dsn");
    assert_eq!(md.driver(), Driver::MariaDb);
    assert_eq!(md.network_options().unwrap().port(), 3_307);
    assert_eq!(md.network_options().unwrap().tls_mode(), TlsMode::Insecure);

    let ms = parse_dsn("sqlserver://sa:Strong!Pass@sql.internal/corp?tls=true").expect("mssql dsn");
    assert_eq!(ms.driver(), Driver::Mssql);
    assert_eq!(ms.network_options().unwrap().port(), 1_433);
    assert_eq!(
        ms.network_options().unwrap().tls_mode(),
        TlsMode::VerifyFull
    );
}

#[test]
fn parse_dsn_rejects_invalid_inputs_and_redacts_secrets() {
    for bad in [
        "",
        "sqlite:",
        "sqlite://",
        "sqlite:./a.db#frag",
        "sqlite:./a.db?unknown=1",
        "oracle://user:secret@host/db",
        "postgres://user:secret@host:0/db",
        "postgres://user:secret@host/db#frag",
        "postgres://host/db",
        "postgres://user:secret@host/",
        "postgres://user:secret@host/a/b",
        "postgres://user:secret@host/db?tls=false&tlsMode=verifyFull",
        "postgres://user:secret@host/db?unknownFlag=1",
        "postgres://user:secret\0@host/db",
    ] {
        let err = parse_dsn(bad).expect_err(bad);
        assert_eq!(err.kind(), ErrorKind::Config, "{bad}");
        let msg = format!("{err} {err:?}");
        assert!(!msg.contains("secret"), "{bad}: {msg}");
        assert!(!msg.contains("host"), "{bad}: {msg}");
    }

    let valid = parse_dsn("postgres://alice:ultra-secret-pw@prod.internal/mydb").unwrap();
    let dbg = format!("{valid:?} {:?}", valid.network_options().unwrap());
    assert!(!dbg.contains("ultra-secret-pw"));
    assert!(!dbg.contains("prod.internal"));
    assert!(!dbg.contains("alice"));
    assert!(!dbg.contains("mydb"));
}

#[test]
fn parse_dsn_handles_multibyte_utf8_prefix_without_panicking() {
    for dsn in [
        "éééé",
        "éééé://host/db",
        "日本語語",
        "sqlité:./app.db",
        "SQLite:./app.db",
    ] {
        let result = parse_dsn(dsn);
        if dsn == "SQLite:./app.db" {
            assert!(result.is_ok(), "case-insensitive sqlite prefix must parse");
        } else {
            assert_eq!(result.expect_err(dsn).kind(), ErrorKind::Config, "{dsn}");
        }
    }
}

#[test]
fn loader_supports_paired_single_and_bindings_and_rejects_invalid_files() {
    let dir = tempdir().expect("tempdir");
    write_file(
        &dir.path().join("0001_create_users.up.sql"),
        "CREATE TABLE {{tbl}} (id INTEGER PRIMARY KEY);",
    );
    write_file(
        &dir.path().join("0001_create_users.down.sql"),
        "DROP TABLE {{tbl}};",
    );
    write_file(
        &dir.path().join("0002_create_posts.sql"),
        "-- header comment\n-- migrate:up\nCREATE TABLE posts (id INTEGER PRIMARY KEY);\n-- migrate:down\nDROP TABLE posts;\n",
    );
    write_file(
        &dir.path().join("0003_irreversible.up.sql"),
        "INSERT INTO posts VALUES (1);",
    );

    let mut bindings = BTreeMap::new();
    bindings.insert("tbl".into(), "app_users".into());
    let loaded = load_migrations_dir(
        dir.path(),
        &LoadOptions {
            bindings: bindings.clone(),
            baseline_version: Some(1),
            dialect: Some(Driver::Postgres),
        },
    )
    .expect("load valid migrations");

    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded[0].version, 1);
    assert_eq!(loaded[0].format, MigrationFormat::Paired);
    assert!(loaded[0].baseline);
    assert!(loaded[0].up_sql.contains("\"app_users\""));
    assert_eq!(loaded[0].bound_driver, Some(Driver::Postgres));

    assert_eq!(loaded[1].version, 2);
    assert_eq!(loaded[1].format, MigrationFormat::SingleFile);
    assert!(loaded[1].has_down());

    assert_eq!(loaded[2].version, 3);
    assert!(!loaded[2].has_down());
    assert_eq!(loaded[2].bound_driver, Some(Driver::Postgres));

    // Negative cases in isolated dirs
    for (fname, content) in [
        ("badname.sql", "-- migrate:up\nSELECT 1;"),
        ("0000_zero.up.sql", "SELECT 1;"),
        ("0001_.up.sql", "SELECT 1;"),
        ("0001_empty.up.sql", "   \n  "),
        ("0001_orphan.down.sql", "DROP TABLE x;"),
        ("0001_no_dir.sql", "SELECT 1;"),
        (
            "0001_dup_up.sql",
            "-- migrate:up\nSELECT 1;\n-- migrate:up\nSELECT 2;",
        ),
        (
            "0001_bad_order.sql",
            "-- migrate:down\nSELECT 1;\n-- migrate:up\nSELECT 2;",
        ),
        (
            "0001_empty_down.sql",
            "-- migrate:up\nSELECT 1;\n-- migrate:down\n   \n",
        ),
        ("0001_nul.up.sql", "SELECT 1;\0"),
    ] {
        let bad_dir = tempdir().expect("bad tempdir");
        write_file(&bad_dir.path().join(fname), content);
        let err = load_migrations_dir(bad_dir.path(), &LoadOptions::default()).expect_err(fname);
        assert_eq!(
            err.code(),
            MigrateErrorCode::InvalidMigration,
            "{fname}: {err}"
        );
    }

    // Mixed single + paired for same version
    let mixed = tempdir().expect("mixed");
    write_file(&mixed.path().join("0001_a.up.sql"), "SELECT 1;");
    write_file(&mixed.path().join("0001_a.sql"), "-- migrate:up\nSELECT 1;");
    assert_eq!(
        load_migrations_dir(mixed.path(), &LoadOptions::default())
            .expect_err("mixed")
            .code(),
        MigrateErrorCode::InvalidMigration
    );

    // Oversized file (> 4 MiB)
    let big = tempdir().expect("big");
    let big_sql = format!("SELECT '{}';", "a".repeat(MAX_MIGRATION_FILE_BYTES + 1));
    write_file(&big.path().join("0001_big.up.sql"), &big_sql);
    assert_eq!(
        load_migrations_dir(big.path(), &LoadOptions::default())
            .expect_err("oversized")
            .code(),
        MigrateErrorCode::InvalidMigration
    );

    // Too many files (> 1,024)
    let many = tempdir().expect("many");
    for i in 1..=(MAX_MIGRATION_FILES + 1) {
        write_file(
            &many.path().join(format!("{i:04}_m{i}.up.sql")),
            "SELECT 1;",
        );
    }
    assert_eq!(
        load_migrations_dir(many.path(), &LoadOptions::default())
            .expect_err("too many")
            .code(),
        MigrateErrorCode::InvalidMigration
    );
}

#[cfg(unix)]
#[test]
fn loader_rejects_symlink_escape_outside_migrations_dir() {
    let outside = tempdir().expect("outside");
    let secret_file = outside.path().join("outside.sql");
    write_file(&secret_file, "SELECT 1;");

    let mig_dir = tempdir().expect("mig_dir");
    std::os::unix::fs::symlink(&secret_file, mig_dir.path().join("0001_escape.up.sql"))
        .expect("symlink");

    let err = load_migrations_dir(mig_dir.path(), &LoadOptions::default())
        .expect_err("symlink escape must fail");
    assert_eq!(err.code(), MigrateErrorCode::InvalidMigration);
}

#[test]
fn scaffold_creates_sequential_paired_and_single_files() {
    let dir = tempdir().expect("tempdir");
    let first = scaffold_migration(dir.path(), "create_users", &ScaffoldOptions::default())
        .expect("scaffold 1");
    assert_eq!(first.version, 1);
    assert_eq!(first.created_paths.len(), 2);
    assert!(dir.path().join("0001_create_users.up.sql").exists());
    assert!(dir.path().join("0001_create_users.down.sql").exists());

    let second = scaffold_migration(
        dir.path(),
        "add_posts",
        &ScaffoldOptions {
            single_file: true,
            no_down: false,
        },
    )
    .expect("scaffold 2");
    assert_eq!(second.version, 2);
    assert_eq!(second.created_paths.len(), 1);
    let body = fs::read_to_string(dir.path().join("0002_add_posts.sql")).unwrap();
    assert!(body.contains("-- migrate:up"));
    assert!(body.contains("-- migrate:down"));

    let third = scaffold_migration(
        dir.path(),
        "seed_data",
        &ScaffoldOptions {
            single_file: false,
            no_down: true,
        },
    )
    .expect("scaffold 3");
    assert_eq!(third.version, 3);
    assert_eq!(third.created_paths.len(), 1);
    assert!(dir.path().join("0003_seed_data.up.sql").exists());
    assert!(!dir.path().join("0003_seed_data.down.sql").exists());
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_end_to_end_lifecycle() {
    let dir = tempdir().expect("mig dir");
    write_file(
        &dir.path().join("0001_users.up.sql"),
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
    );
    write_file(&dir.path().join("0001_users.down.sql"), "DROP TABLE users;");
    write_file(
        &dir.path().join("0002_posts.sql"),
        "-- migrate:up\nCREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL);\n-- migrate:down\nDROP TABLE posts;\n",
    );
    write_file(
        &dir.path().join("0003_seed.up.sql"),
        "INSERT INTO users (id, name) VALUES (1, 'Ada');",
    );

    let db = Db::open(&parse_dsn("sqlite::memory:").unwrap())
        .await
        .expect("open memory sqlite");

    // 1. status() on uninitialized DB must NOT create ledger tables!
    let st0 = status(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &MigrateOptions::default(),
    )
    .await
    .expect("status on empty DB");
    assert!(!st0.initialized);
    assert!(st0.healthy);
    assert_eq!(st0.applied.len(), 0);
    assert_eq!(st0.pending.len(), 3);
    let tables_after_status = db
        .query(
            "SELECT name FROM sqlite_master WHERE type='table'",
            &vaeljs_dbapi::Params::none(),
        )
        .await
        .unwrap();
    assert!(
        tables_after_status.is_empty(),
        "read-only status() must not create any tables"
    );

    // 2. plan() on empty DB must also NOT create ledger tables!
    let pl = plan(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &PlanOptions {
            common: MigrateOptions::default(),
            direction: PlanDirection::Up,
            step: Some(2),
            to: None,
        },
    )
    .await
    .expect("plan up step 2");
    assert_eq!(pl.steps.len(), 2);
    assert_eq!(pl.target_version, Some(2));
    let tables_after_plan = db
        .query(
            "SELECT name FROM sqlite_master WHERE type='table'",
            &vaeljs_dbapi::Params::none(),
        )
        .await
        .unwrap();
    assert!(tables_after_plan.is_empty());

    // 3. up --step 1
    let r1 = up(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &UpOptions {
            common: MigrateOptions::default(),
            step: Some(1),
            to: None,
        },
    )
    .await
    .expect("up step 1");
    assert_eq!(r1.applied.len(), 1);
    assert_eq!(r1.current_version, Some(1));

    // 4. up --to 2
    let r2 = up(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &UpOptions {
            common: MigrateOptions::default(),
            step: None,
            to: Some(2),
        },
    )
    .await
    .expect("up to 2");
    assert_eq!(r2.applied.len(), 1);
    assert_eq!(r2.applied[0].version, 2);
    assert_eq!(r2.current_version, Some(2));

    // 5. up remaining
    let r3 = up(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &UpOptions::default(),
    )
    .await
    .expect("up all");
    assert_eq!(r3.applied.len(), 1);
    assert_eq!(r3.applied[0].version, 3);
    assert_eq!(r3.current_version, Some(3));

    // 6. verify() clean
    let v_ok = verify(
        MigrationSource::Dir(dir.path()),
        Some(MigrationTarget::Db(&db)),
        &MigrateOptions::default(),
    )
    .await
    .expect("verify clean");
    assert!(v_ok.valid);
    assert_eq!(v_ok.applied_count, 3);
    assert_eq!(v_ok.pending_count, 0);

    // 7. down on irreversible v3 must fail with MissingDown!
    let missing_down = down(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &DownOptions::default(),
    )
    .await
    .expect_err("v3 has no down SQL");
    assert_eq!(missing_down.code(), MigrateErrorCode::MissingDown);

    // 8. Tamper v1 SQL -> status detects drift, verify/up/plan reject with Drift!
    let orig_v1 = fs::read_to_string(dir.path().join("0001_users.up.sql")).unwrap();
    write_file(
        &dir.path().join("0001_users.up.sql"),
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, extra INT);",
    );
    let st_drift = status(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &MigrateOptions::default(),
    )
    .await
    .expect("status reports drift without crashing");
    assert!(!st_drift.healthy);
    assert_eq!(st_drift.drift.as_ref().unwrap().kind, "modified");

    let verify_drift = verify(
        MigrationSource::Dir(dir.path()),
        Some(MigrationTarget::Db(&db)),
        &MigrateOptions::default(),
    )
    .await
    .expect_err("verify rejects tampered checksum");
    assert_eq!(verify_drift.code(), MigrateErrorCode::Drift);

    // Restore v1
    write_file(&dir.path().join("0001_users.up.sql"), &orig_v1);

    // 9. Unsupported reconcile on SQLite
    let rec_err = reconcile(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        ReconcileOutcome::Applied,
        &MigrateOptions::default(),
    )
    .await
    .expect_err("reconcile unsupported on sqlite");
    assert_eq!(rec_err.code(), MigrateErrorCode::Unsupported);

    // 10. Flatten v1..=3 into baseline v4
    let base_dir = tempdir().expect("base dir");
    let baseline_path = base_dir.path().join("0004_baseline.up.sql");
    write_file(
        &baseline_path,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
    );
    flatten(
        MigrationTarget::Db(&db),
        FlattenOptions {
            common: MigrateOptions::default(),
            legacy: MigrationSource::Dir(dir.path()),
            legacy_max_version: None,
            baseline: FlattenBaseline::File(&baseline_path),
        },
    )
    .await
    .expect("flatten sqlite");

    // Verify down across baseline is blocked!
    let base_down = down(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(base_dir.path()),
        &DownOptions {
            common: MigrateOptions {
                baseline_version: Some(4),
                ..Default::default()
            },
            step: Some(1),
            to: None,
        },
    )
    .await
    .expect_err("cannot roll back across baseline");
    assert_eq!(base_down.code(), MigrateErrorCode::Baseline);
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn memory_sqlite_migrations_reject_pragma_and_transaction_control_like_file_sqlite() {
    for sql in [
        "PRAGMA user_version = 1; CREATE TABLE t (id INTEGER PRIMARY KEY);",
        "COMMIT; CREATE TABLE t2 (id INTEGER PRIMARY KEY); BEGIN;",
    ] {
        // `:memory:` must enforce the same trusted-script preflight as
        // file-backed SQLite (`trusted_sql::preflight`).
        let dir = tempdir().expect("mig dir");
        write_file(&dir.path().join("0001_bad.up.sql"), sql);
        let db = Db::open(&parse_dsn("sqlite::memory:").unwrap())
            .await
            .expect("open memory sqlite");
        let err = up(
            MigrationTarget::Db(&db),
            MigrationSource::Dir(dir.path()),
            &UpOptions::default(),
        )
        .await
        .expect_err(sql);
        let _ = err;

        // Parity: the same script is rejected against a file-backed DB.
        let file_dir = tempdir().expect("db dir");
        let db_path = file_dir.path().join("app.db");
        let dsn = format!("sqlite://{}", db_path.display());
        let file_err = up(
            MigrationTarget::Config(&parse_dsn(&dsn).unwrap()),
            MigrationSource::Dir(dir.path()),
            &UpOptions::default(),
        )
        .await
        .expect_err(sql);
        let _ = file_err;
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_migrations_allow_raise_abort_trigger_and_on_conflict_abort() {
    // neotales-dbapi 0.1.1 relaxes `trusted_sql::preflight`: `ABORT` is
    // transaction control on non-SQLite dialects but the SQLite
    // `RAISE(ABORT, ...)` trigger action and `ON CONFLICT ABORT` clause in
    // the SQLite family. Both `:memory:` and file-backed SQLite must accept
    // those migrations (and the append-only trigger must still fire).
    let dir = tempdir().expect("mig dir");
    write_file(
        &dir.path().join("0001_auth_audit.up.sql"),
        "CREATE TABLE auth_audit (id INTEGER PRIMARY KEY, event TEXT NOT NULL);",
    );
    write_file(
        &dir.path().join("0002_no_update_trigger.up.sql"),
        "CREATE TRIGGER auth_audit_no_update BEFORE UPDATE ON auth_audit BEGIN SELECT RAISE(ABORT, 'append-only'); END;",
    );
    write_file(
        &dir.path().join("0003_conflict_abort.up.sql"),
        "CREATE TABLE conflict_abort_items (id INTEGER PRIMARY KEY ON CONFLICT ABORT, label TEXT NOT NULL);",
    );

    // `:memory:` parity: the in-memory session path preflights through the
    // same upstream gate as file-backed SQLite.
    let db = Db::open(&parse_dsn("sqlite::memory:").unwrap())
        .await
        .expect("open memory sqlite");
    up(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(dir.path()),
        &UpOptions::default(),
    )
    .await
    .expect("memory sqlite ABORT-clause migrations apply");
    db.execute(
        "INSERT INTO auth_audit (id, event) VALUES (1, 'created')",
        &vaeljs_dbapi::Params::none(),
    )
    .await
    .expect("insert audit row");
    let update_err = db
        .execute(
            "UPDATE auth_audit SET event = 'tampered' WHERE id = 1",
            &vaeljs_dbapi::Params::none(),
        )
        .await
        .expect_err("append-only trigger must block UPDATE");
    assert_eq!(update_err.kind(), ErrorKind::Database);
    assert_eq!(
        update_err.database_kind(),
        Some(ProviderErrorKind::Constraint)
    );
    let row = db
        .query_one(
            "SELECT event FROM auth_audit WHERE id = 1",
            &vaeljs_dbapi::Params::none(),
        )
        .await
        .expect("read audit row")
        .expect("one audit row");
    assert_eq!(row.read::<String>("event").expect("event value"), "created");

    // File-backed parity through the upstream SQLite provider.
    let file_dir = tempdir().expect("db dir");
    let db_path = file_dir.path().join("app.db");
    let dsn = format!("sqlite://{}", db_path.display());
    up(
        MigrationTarget::Config(&parse_dsn(&dsn).unwrap()),
        MigrationSource::Dir(dir.path()),
        &UpOptions::default(),
    )
    .await
    .expect("file sqlite ABORT-clause migrations apply");
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_down_step_and_to_and_untracked_objects() {
    let dir = tempdir().expect("mig dir");
    write_file(
        &dir.path().join("0001_a.up.sql"),
        "CREATE TABLE a (id INTEGER PRIMARY KEY);",
    );
    write_file(&dir.path().join("0001_a.down.sql"), "DROP TABLE a;");
    write_file(
        &dir.path().join("0002_b.up.sql"),
        "CREATE TABLE b (id INTEGER PRIMARY KEY);",
    );
    write_file(&dir.path().join("0002_b.down.sql"), "DROP TABLE b;");

    let file_dir = tempdir().expect("db dir");
    let db_path = file_dir.path().join("app.db");
    let dsn = format!("sqlite://{}", db_path.display());

    up(
        MigrationTarget::Config(&parse_dsn(&dsn).unwrap()),
        MigrationSource::Dir(dir.path()),
        &UpOptions::default(),
    )
    .await
    .expect("up all");

    // down --to 1 reverts v2 only
    let d1 = down(
        MigrationTarget::Config(&parse_dsn(&dsn).unwrap()),
        MigrationSource::Dir(dir.path()),
        &DownOptions {
            common: MigrateOptions::default(),
            step: None,
            to: Some(1),
        },
    )
    .await
    .expect("down to 1");
    assert_eq!(d1.applied.len(), 1);
    assert_eq!(d1.applied[0].version, 2);
    assert_eq!(d1.current_version, Some(1));

    // down --step 1 reverts v1
    let d2 = down(
        MigrationTarget::Config(&parse_dsn(&dsn).unwrap()),
        MigrationSource::Dir(dir.path()),
        &DownOptions {
            common: MigrateOptions::default(),
            step: Some(1),
            to: None,
        },
    )
    .await
    .expect("down step 1");
    assert_eq!(d2.applied.len(), 1);
    assert_eq!(d2.applied[0].version, 1);
    assert_eq!(d2.current_version, None);
}

#[tokio::test]
async fn unsupported_driver_returns_driver_unavailable_without_leaking_secrets() {
    let cfg = DbConfig::from_json(
        r#"{"driver":"postgres","host":"secret-host.internal","database":"app","user":"alice","password":"my-secret-password"}"#,
    )
    .unwrap();
    if cfg!(not(feature = "postgres")) {
        let dir = tempdir().expect("dir");
        write_file(&dir.path().join("0001_init.up.sql"), "SELECT 1;");
        let err = status(
            MigrationTarget::Config(&cfg),
            MigrationSource::Dir(dir.path()),
            &MigrateOptions::default(),
        )
        .await
        .expect_err("postgres unavailable");
        assert_eq!(err.code(), MigrateErrorCode::DriverUnavailable);
        let text = format!("{err} {err:?}");
        assert!(!text.contains("my-secret-password"));
        assert!(!text.contains("secret-host.internal"));
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn readonly_sqlite_inspection_never_creates_file_or_mutates_journal_mode() {
    use vaeljs_dbapi::SqliteConfig;
    use vaeljs_dbapi::migrate::{MigrateOptions, PlanOptions, plan, verify};

    let mig_dir = tempdir().expect("mig dir");
    write_file(
        &mig_dir.path().join("0001_init.up.sql"),
        "CREATE TABLE items (id INTEGER PRIMARY KEY);",
    );
    write_file(
        &mig_dir.path().join("0001_init.down.sql"),
        "DROP TABLE items;",
    );

    let db_dir = tempdir().expect("db dir");
    let missing_db = db_dir.path().join("does_not_exist.sqlite");
    let cfg = DbConfig::sqlite(SqliteConfig::new(&missing_db));

    let st = status(
        MigrationTarget::Config(&cfg),
        MigrationSource::Dir(mig_dir.path()),
        &MigrateOptions::default(),
    )
    .await
    .expect("status on missing sqlite");
    assert!(!st.initialized);
    assert_eq!(st.pending.len(), 1);
    assert!(!missing_db.exists(), "status must not create missing file");

    let pl = plan(
        MigrationTarget::Config(&cfg),
        MigrationSource::Dir(mig_dir.path()),
        &PlanOptions::default(),
    )
    .await
    .expect("plan on missing sqlite");
    assert_eq!(pl.steps.len(), 1);
    assert!(!missing_db.exists(), "plan must not create missing file");

    let vr = verify(
        MigrationSource::Dir(mig_dir.path()),
        Some(MigrationTarget::Config(&cfg)),
        &MigrateOptions::default(),
    )
    .await
    .expect("verify on missing sqlite");
    assert!(vr.valid);
    assert!(!missing_db.exists(), "verify must not create missing file");

    // Existing DB in rollback (DELETE) journal mode must stay in DELETE mode after inspection.
    let existing_db = db_dir.path().join("rollback.sqlite");
    {
        let conn = rusqlite::Connection::open(&existing_db).expect("create rollback db");
        conn.execute_batch(
            "PRAGMA journal_mode = DELETE; CREATE TABLE t (id INTEGER PRIMARY KEY);",
        )
        .expect("init rollback db");
    }
    let existing_cfg = DbConfig::sqlite(SqliteConfig::new(&existing_db));
    let st2 = status(
        MigrationTarget::Config(&existing_cfg),
        MigrationSource::Dir(mig_dir.path()),
        &MigrateOptions::default(),
    )
    .await
    .expect("status on existing rollback db");
    assert!(!st2.initialized);
    assert!(!db_dir.path().join("rollback.sqlite-wal").exists());
    let mode: String = rusqlite::Connection::open(&existing_db)
        .expect("reopen")
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .expect("journal_mode");
    assert_eq!(mode.to_lowercase(), "delete");
}

#[cfg(unix)]
#[test]
fn loader_rejects_in_dir_symlinks_with_nofollow_and_enforces_aggregate_cap() {
    use vaeljs_dbapi::migrate::{
        LoadOptions, MAX_TOTAL_MIGRATION_BYTES, MigrationDef, MigrationFormat, load_migrations_dir,
    };

    let mig_dir = tempdir().expect("mig dir");
    let real = mig_dir.path().join("real.sql");
    write_file(&real, "CREATE TABLE a (id INT);");
    std::os::unix::fs::symlink(&real, mig_dir.path().join("0001_a.up.sql"))
        .expect("in-dir symlink");
    let err = load_migrations_dir(mig_dir.path(), &LoadOptions::default())
        .expect_err("O_NOFOLLOW must reject symlink migration files");
    assert_eq!(err.code(), MigrateErrorCode::InvalidMigration);

    // 9 migrations of ~4 MiB each exceed the 32 MiB aggregate cap.
    let huge_dir = tempdir().expect("huge dir");
    let chunk = format!("-- {}", "a".repeat(4 * 1024 * 1024 - 16));
    for v in 1..=9 {
        write_file(&huge_dir.path().join(format!("{v:04}_big.up.sql")), &chunk);
    }
    assert!(9 * chunk.len() > MAX_TOTAL_MIGRATION_BYTES);
    let agg_err = load_migrations_dir(huge_dir.path(), &LoadOptions::default())
        .expect_err("aggregate > 32 MiB must fail");
    assert_eq!(agg_err.code(), MigrateErrorCode::InvalidMigration);

    // Loaded definitions via compile_migrations also enforce 32 MiB aggregate cap.
    let defs: Vec<MigrationDef> = (1..=9)
        .map(|v| MigrationDef {
            version: v,
            name: format!("big_{v}"),
            up_sql: chunk.clone(),
            down_sql: None,
            checksum: String::new(),
            baseline: false,
            format: MigrationFormat::Paired,
            bound_driver: None,
        })
        .collect();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let offline_err = rt
        .block_on(verify(
            MigrationSource::Loaded(&defs),
            None,
            &MigrateOptions::default(),
        ))
        .expect_err("Loaded > 32 MiB must fail");
    assert_eq!(offline_err.code(), MigrateErrorCode::InvalidMigration);

    #[cfg(feature = "sqlite")]
    {
        use vaeljs_dbapi::SqliteConfig;
        let mem = rt
            .block_on(Db::open(&DbConfig::sqlite(
                SqliteConfig::new(":memory:").with_max_connections(1),
            )))
            .unwrap();
        let loaded_err = rt
            .block_on(verify(
                MigrationSource::Loaded(&defs),
                Some(MigrationTarget::Db(&mem)),
                &MigrateOptions::default(),
            ))
            .expect_err("Loaded > 32 MiB must fail");
        assert_eq!(loaded_err.code(), MigrateErrorCode::InvalidMigration);
    }
}
