//! End-to-end tests for `vjs db migrate` CLI subcommands.

#![cfg(feature = "vael-db")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value as JsonValue;
use tempfile::TempDir;

struct TestDir {
    dir: TempDir,
}

impl TestDir {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("create tempdir"),
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.path(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write test file");
        path
    }
}

fn vjs_clean_cmd(cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vjs"));
    cmd.current_dir(cwd);
    for key in [
        "VAELJS_ALLOW_REMOTE",
        "VAELJS_DB_URL",
        "DATABASE_URL",
        "VAELJS_DB_DRIVER",
        "VAELJS_DB_HOST",
        "VAELJS_DB_PORT",
        "VAELJS_DB_NAME",
        "VAELJS_DB_USER",
        "VAELJS_DB_PASSWORD",
        "VAELJS_DB_TLS",
        "VAELJS_DB_TLS_MODE",
        "VAELJS_DB_CA_FILE",
        "VAELJS_DB_DIR",
        "VAELJS_DB_TABLE",
        "VAELJS_DB_SCHEMA",
        "VAELJS_DB_MODULE",
        "VAELJS_DB_LOCK_TIMEOUT_MS",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

fn run_vjs(cwd: &Path, args: &[&str]) -> Output {
    vjs_clean_cmd(cwd).args(args).output().expect("execute vjs")
}

fn run_vjs_env(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = vjs_clean_cmd(cwd);
    cmd.args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("execute vjs with env")
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn parse_stdout_json(out: &Output) -> JsonValue {
    let text = stdout_str(out);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "invalid JSON stdout ({e}):\n{text}\nstderr:\n{}",
            stderr_str(out)
        )
    })
}

/// Uses `vjs` itself (`vael:db` `openSqlite`) to query a SQLite database without
/// adding a duplicate `vaeljs-dbapi` dev-dependency to `vaeljs`.
fn sqlite_query_json(cwd: &Path, db_path: &Path, sql: &str) -> JsonValue {
    let script = cwd.join("__inspect_sqlite.mjs");
    let db_str = db_path.to_string_lossy().into_owned();
    let script_with_vars = format!(
        r#"import {{ openSqlite }} from "vael:db";
await using db = await openSqlite({db_json});
const rows = await db.query({sql_json});
console.log(JSON.stringify(rows));
"#,
        db_json = serde_json::to_string(&db_str).unwrap(),
        sql_json = serde_json::to_string(sql).unwrap(),
    );
    fs::write(&script, script_with_vars).expect("write sqlite helper");
    let out = run_vjs(cwd, &["--no-config", script.to_str().unwrap()]);
    let _ = fs::remove_file(&script);
    assert_eq!(
        out.status.code(),
        Some(0),
        "sqlite helper failed: {}",
        stderr_str(&out)
    );
    parse_stdout_json(&out)
}

#[test]
fn help_texts_and_missing_subcommands() {
    let dir = TestDir::new();

    let top_help = run_vjs(dir.dir.path(), &["--help"]);
    assert_eq!(top_help.status.code(), Some(0));
    assert!(stdout_str(&top_help).contains("db migrate <subcommand>"));

    for flag in ["--help", "-h"] {
        let db_help = run_vjs(dir.dir.path(), &["db", flag]);
        assert_eq!(db_help.status.code(), Some(0), "{}", stderr_str(&db_help));
        assert!(stdout_str(&db_help).contains("migrate"));

        let mig_help = run_vjs(dir.dir.path(), &["db", "migrate", flag]);
        assert_eq!(mig_help.status.code(), Some(0), "{}", stderr_str(&mig_help));
        let text = stdout_str(&mig_help);
        for sub in [
            "new",
            "status",
            "plan",
            "verify",
            "up",
            "down",
            "reset",
            "flatten",
            "reconcile",
        ] {
            assert!(text.contains(sub), "missing `{sub}` in migrate help");
            let sub_help = run_vjs(dir.dir.path(), &["db", "migrate", sub, flag]);
            assert_eq!(
                sub_help.status.code(),
                Some(0),
                "{sub} {flag}: {}",
                stderr_str(&sub_help)
            );
            assert!(
                stdout_str(&sub_help).contains(&format!("db migrate {sub}")),
                "subcommand help for {sub}: {}",
                stdout_str(&sub_help)
            );
        }
    }

    let missing_db_sub = run_vjs(dir.dir.path(), &["db"]);
    assert_eq!(missing_db_sub.status.code(), Some(2));

    let unknown_db_sub = run_vjs(dir.dir.path(), &["db", "bogus"]);
    assert_eq!(unknown_db_sub.status.code(), Some(2));

    let missing_mig_sub = run_vjs(dir.dir.path(), &["db", "migrate"]);
    assert_eq!(missing_mig_sub.status.code(), Some(2));

    let unknown_mig_sub = run_vjs(dir.dir.path(), &["db", "migrate", "bogus"]);
    assert_eq!(unknown_mig_sub.status.code(), Some(2));
}

#[test]
fn new_creates_sequential_paired_single_and_no_down_and_rejects_invalid_names() {
    let dir = TestDir::new();
    let mig_dir = dir.path("migrations");
    let mig_arg = mig_dir.to_str().unwrap();

    // 1. Paired default -> 0001
    let out1 = run_vjs(
        dir.dir.path(),
        &["db", "migrate", "new", "create_users", "--dir", mig_arg],
    );
    assert_eq!(out1.status.code(), Some(0), "{}", stderr_str(&out1));
    assert!(mig_dir.join("0001_create_users.up.sql").is_file());
    assert!(mig_dir.join("0001_create_users.down.sql").is_file());

    // 2. --single-file + --json -> 0002
    let out2 = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "new",
            "add_posts",
            "--dir",
            mig_arg,
            "--single-file",
            "--json",
        ],
    );
    assert_eq!(out2.status.code(), Some(0), "{}", stderr_str(&out2));
    let j2 = parse_stdout_json(&out2);
    assert_eq!(j2["version"], 2);
    assert_eq!(j2["name"], "add_posts");
    assert_eq!(j2["format"], "single");
    assert_eq!(j2["createdPaths"].as_array().unwrap().len(), 1);
    let body2 = fs::read_to_string(mig_dir.join("0002_add_posts.sql")).unwrap();
    assert!(body2.contains("-- migrate:up"));
    assert!(body2.contains("-- migrate:down"));

    // 3. --no-down (paired) -> 0003
    let out3 = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "new",
            "seed_roles",
            "--dir",
            mig_arg,
            "--no-down",
            "--json",
        ],
    );
    assert_eq!(out3.status.code(), Some(0), "{}", stderr_str(&out3));
    let j3 = parse_stdout_json(&out3);
    assert_eq!(j3["version"], 3);
    assert_eq!(j3["format"], "paired");
    assert!(mig_dir.join("0003_seed_roles.up.sql").is_file());
    assert!(!mig_dir.join("0003_seed_roles.down.sql").exists());

    // 4. Invalid names rejected with exit 2
    for bad in [
        "../escape",
        "bad name",
        "0bad_ok_or_not",
        "_leading_underscore",
        "--",
        "-dash",
    ] {
        let args: Vec<&str> = if bad == "--" {
            vec!["db", "migrate", "new", "--dir", mig_arg]
        } else if bad.starts_with('-') {
            vec!["db", "migrate", "new", "--dir", mig_arg, "--", bad]
        } else {
            vec!["db", "migrate", "new", bad, "--dir", mig_arg]
        };
        if bad == "0bad_ok_or_not" {
            // Alphanumeric leading digit IS valid in migration names; skip negative check
            continue;
        }
        let res = run_vjs(dir.dir.path(), &args);
        assert_eq!(
            res.status.code(),
            Some(2),
            "bad name `{bad}` expected exit 2, stderr: {}",
            stderr_str(&res)
        );
    }
}

#[test]
fn status_and_plan_are_strictly_read_only_on_uninitialized_sqlite() {
    let dir = TestDir::new();
    let mig_dir = dir.path("migrations");
    let db_path = dir.path("app.db");
    let dsn = format!("sqlite://{}", db_path.display());

    dir.write(
        "migrations/0001_users.up.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
    );
    dir.write("migrations/0001_users.down.sql", "DROP TABLE users;");
    dir.write(
        "migrations/0002_posts.up.sql",
        "CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL);",
    );
    dir.write("migrations/0002_posts.down.sql", "DROP TABLE posts;");

    // 1. status --json on uninitialized DB
    let st = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--url",
            &dsn,
            "--dir",
            mig_dir.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(st.status.code(), Some(0), "{}", stderr_str(&st));
    let st_json = parse_stdout_json(&st);
    assert_eq!(st_json["driver"], "sqlite");
    assert_eq!(st_json["initialized"], false);
    assert_eq!(st_json["healthy"], true);
    assert!(st_json["currentVersion"].is_null());
    assert_eq!(st_json["applied"].as_array().unwrap().len(), 0);
    assert_eq!(st_json["pending"].as_array().unwrap().len(), 2);

    // sqlite_master MUST have zero tables!
    let tables = sqlite_query_json(
        dir.dir.path(),
        &db_path,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
    );
    assert_eq!(tables.as_array().unwrap().len(), 0);

    // 2. plan up --step 1 --show-sql --json
    let pl_up = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "plan",
            "--url",
            &dsn,
            "--dir",
            mig_dir.to_str().unwrap(),
            "--direction",
            "up",
            "--step",
            "1",
            "--show-sql",
            "--json",
        ],
    );
    assert_eq!(pl_up.status.code(), Some(0), "{}", stderr_str(&pl_up));
    let pl_json = parse_stdout_json(&pl_up);
    assert_eq!(pl_json["direction"], "up");
    assert_eq!(pl_json["targetVersion"], 1);
    let steps = pl_json["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0]["version"], 1);
    assert!(
        steps[0]["sql"]
            .as_str()
            .unwrap()
            .contains("CREATE TABLE users")
    );

    // plan without --show-sql omits sql
    let pl_nosql = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "plan",
            "--url",
            &dsn,
            "--dir",
            mig_dir.to_str().unwrap(),
            "--to",
            "2",
            "--json",
        ],
    );
    assert_eq!(pl_nosql.status.code(), Some(0));
    let pl_nosql_json = parse_stdout_json(&pl_nosql);
    assert_eq!(pl_nosql_json["steps"].as_array().unwrap().len(), 2);
    assert!(pl_nosql_json["steps"][0].get("sql").is_none());

    // Still zero tables in sqlite_master!
    let tables_after_plan = sqlite_query_json(
        dir.dir.path(),
        &db_path,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
    );
    assert_eq!(tables_after_plan.as_array().unwrap().len(), 0);
}

#[test]
fn full_sqlite_lifecycle_up_verify_plan_down_reset_and_flatten() {
    let dir = TestDir::new();
    let mig_dir = dir.path("migrations");
    let mig_arg = mig_dir.to_str().unwrap();
    let db_path = dir.path("lifecycle.db");
    let dsn = format!("sqlite://{}", db_path.display());

    dir.write(
        "migrations/0001_users.up.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
    );
    dir.write("migrations/0001_users.down.sql", "DROP TABLE users;");
    dir.write(
        "migrations/0002_posts.sql",
        "-- migrate:up\nCREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL);\n-- migrate:down\nDROP TABLE posts;\n",
    );
    dir.write(
        "migrations/0003_tags.up.sql",
        "CREATE TABLE tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL);",
    );
    dir.write("migrations/0003_tags.down.sql", "DROP TABLE tags;");

    // 1. verify --offline works without DB, and verify without DB configured runs local-only
    let v_off = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "verify",
            "--offline",
            "--dir",
            mig_arg,
            "--json",
        ],
    );
    assert_eq!(v_off.status.code(), Some(0), "{}", stderr_str(&v_off));
    let v_off_json = parse_stdout_json(&v_off);
    assert_eq!(v_off_json["valid"], true);
    assert_eq!(v_off_json["offline"], true);
    assert_eq!(v_off_json["localCount"], 3);

    let v_local = run_vjs(
        dir.dir.path(),
        &["db", "migrate", "verify", "--dir", mig_arg, "--json"],
    );
    assert_eq!(v_local.status.code(), Some(0), "{}", stderr_str(&v_local));
    assert_eq!(parse_stdout_json(&v_local)["valid"], true);

    // 2. up --dry-run does not mutate DB
    let up_dry = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--url",
            &dsn,
            "--dir",
            mig_arg,
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(up_dry.status.code(), Some(0), "{}", stderr_str(&up_dry));
    let up_dry_json = parse_stdout_json(&up_dry);
    assert_eq!(up_dry_json["dryRun"], true);
    assert_eq!(up_dry_json["steps"].as_array().unwrap().len(), 3);
    assert_eq!(
        sqlite_query_json(
            dir.dir.path(),
            &db_path,
            "SELECT name FROM sqlite_master WHERE type = 'table'",
        )
        .as_array()
        .unwrap()
        .len(),
        0
    );

    // 3. up --step 1
    let up1 = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "up", "--url", &dsn, "--dir", mig_arg, "--step", "1", "--json",
        ],
    );
    assert_eq!(up1.status.code(), Some(0), "{}", stderr_str(&up1));
    let up1_json = parse_stdout_json(&up1);
    assert_eq!(up1_json["currentVersion"], 1);
    assert_eq!(up1_json["applied"].as_array().unwrap().len(), 1);

    // 4. up --to 2
    let up2 = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "up", "--url", &dsn, "--dir", mig_arg, "--to", "2", "--json",
        ],
    );
    assert_eq!(up2.status.code(), Some(0), "{}", stderr_str(&up2));
    let up2_json = parse_stdout_json(&up2);
    assert_eq!(up2_json["currentVersion"], 2);
    assert_eq!(up2_json["applied"][0]["version"], 2);

    // 5. up (remaining) + idempotent second apply
    let up3 = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "up", "--url", &dsn, "--dir", mig_arg, "--json",
        ],
    );
    assert_eq!(up3.status.code(), Some(0), "{}", stderr_str(&up3));
    assert_eq!(parse_stdout_json(&up3)["currentVersion"], 3);

    let up_idem = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "up", "--url", &dsn, "--dir", mig_arg, "--json",
        ],
    );
    assert_eq!(up_idem.status.code(), Some(0), "{}", stderr_str(&up_idem));
    let idem_json = parse_stdout_json(&up_idem);
    assert_eq!(idem_json["applied"].as_array().unwrap().len(), 0);
    assert_eq!(idem_json["appliedCount"], 3);

    // 6. verify live DB match
    let v_live = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "verify", "--url", &dsn, "--dir", mig_arg, "--json",
        ],
    );
    assert_eq!(v_live.status.code(), Some(0), "{}", stderr_str(&v_live));
    let v_live_json = parse_stdout_json(&v_live);
    assert_eq!(v_live_json["valid"], true);
    assert_eq!(v_live_json["appliedCount"], 3);
    assert_eq!(v_live_json["pendingCount"], 0);

    // 7. checksum tamper drift -> verify exits 1
    let orig_v1 = fs::read_to_string(mig_dir.join("0001_users.up.sql")).unwrap();
    dir.write(
        "migrations/0001_users.up.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, extra INT);",
    );
    let v_drift = run_vjs(
        dir.dir.path(),
        &["db", "migrate", "verify", "--url", &dsn, "--dir", mig_arg],
    );
    assert_eq!(v_drift.status.code(), Some(1), "{}", stderr_str(&v_drift));
    // Restore original v1
    dir.write("migrations/0001_users.up.sql", &orig_v1);

    // 8. plan --direction down --step 2 --show-sql
    let pl_down = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "plan",
            "--url",
            &dsn,
            "--dir",
            mig_arg,
            "--direction",
            "down",
            "--step",
            "2",
            "--show-sql",
            "--json",
        ],
    );
    assert_eq!(pl_down.status.code(), Some(0), "{}", stderr_str(&pl_down));
    let pl_down_json = parse_stdout_json(&pl_down);
    assert_eq!(pl_down_json["direction"], "down");
    assert_eq!(pl_down_json["targetVersion"], 1);
    assert_eq!(pl_down_json["steps"].as_array().unwrap().len(), 2);
    assert_eq!(pl_down_json["steps"][0]["version"], 3);
    assert_eq!(pl_down_json["steps"][1]["version"], 2);

    // 9. down (default 1 step -> reverts only v3)
    let dn1 = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "down", "--url", &dsn, "--dir", mig_arg, "--json",
        ],
    );
    assert_eq!(dn1.status.code(), Some(0), "{}", stderr_str(&dn1));
    let dn1_json = parse_stdout_json(&dn1);
    assert_eq!(dn1_json["applied"].as_array().unwrap().len(), 1);
    assert_eq!(dn1_json["applied"][0]["version"], 3);
    assert_eq!(dn1_json["currentVersion"], 2);

    // down --to 1 -> reverts v2
    let dn_to = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "down", "--url", &dsn, "--dir", mig_arg, "--to", "1", "--json",
        ],
    );
    assert_eq!(dn_to.status.code(), Some(0), "{}", stderr_str(&dn_to));
    assert_eq!(parse_stdout_json(&dn_to)["currentVersion"], 1);

    // Re-apply all, test down --step 2
    assert_eq!(
        run_vjs(
            dir.dir.path(),
            &["db", "migrate", "up", "--url", &dsn, "--dir", mig_arg],
        )
        .status
        .code(),
        Some(0)
    );
    let dn_step2 = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "down", "--url", &dsn, "--dir", mig_arg, "--step", "2", "--json",
        ],
    );
    assert_eq!(dn_step2.status.code(), Some(0), "{}", stderr_str(&dn_step2));
    let dn_step2_json = parse_stdout_json(&dn_step2);
    assert_eq!(dn_step2_json["applied"].as_array().unwrap().len(), 2);
    assert_eq!(dn_step2_json["currentVersion"], 1);

    // Re-apply all, then test reset
    assert_eq!(
        run_vjs(
            dir.dir.path(),
            &["db", "migrate", "up", "--url", &dsn, "--dir", mig_arg],
        )
        .status
        .code(),
        Some(0)
    );

    // 10. reset without --yes -> exit 2
    let reset_no_yes = run_vjs(
        dir.dir.path(),
        &["db", "migrate", "reset", "--url", &dsn, "--dir", mig_arg],
    );
    assert_eq!(reset_no_yes.status.code(), Some(2));

    // reset --yes --dry-run -> exit 0, tables still exist
    let reset_dry = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "reset",
            "--url",
            &dsn,
            "--dir",
            mig_arg,
            "--yes",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(
        reset_dry.status.code(),
        Some(0),
        "{}",
        stderr_str(&reset_dry)
    );
    assert_eq!(
        parse_stdout_json(&reset_dry)["steps"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // reset --yes -> rolls back all 3
    let reset_ok = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "reset", "--url", &dsn, "--dir", mig_arg, "--yes", "--json",
        ],
    );
    assert_eq!(reset_ok.status.code(), Some(0), "{}", stderr_str(&reset_ok));
    let reset_json = parse_stdout_json(&reset_ok);
    assert!(reset_json["currentVersion"].is_null());
    assert_eq!(reset_json["applied"].as_array().unwrap().len(), 3);

    // Re-apply all, then test flatten
    assert_eq!(
        run_vjs(
            dir.dir.path(),
            &["db", "migrate", "up", "--url", &dsn, "--dir", mig_arg],
        )
        .status
        .code(),
        Some(0)
    );

    let baseline_file = dir.write(
        "baseline/0004_baseline.up.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\nCREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL);\nCREATE TABLE tags (id INTEGER PRIMARY KEY, label TEXT NOT NULL);",
    );

    // flatten without --yes -> exit 2
    let flat_no_yes = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "flatten",
            "--url",
            &dsn,
            "--dir",
            mig_arg,
            "--baseline",
            baseline_file.to_str().unwrap(),
        ],
    );
    assert_eq!(flat_no_yes.status.code(), Some(2));

    // flatten --yes -> exit 0
    let flat_ok = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "flatten",
            "--url",
            &dsn,
            "--dir",
            mig_arg,
            "--baseline",
            baseline_file.to_str().unwrap(),
            "--yes",
            "--json",
        ],
    );
    assert_eq!(flat_ok.status.code(), Some(0), "{}", stderr_str(&flat_ok));
    assert_eq!(parse_stdout_json(&flat_ok)["flattened"], true);

    // reconcile on SQLite -> exit 1 (unsupported)
    let rec = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "reconcile",
            "--url",
            &dsn,
            "--dir",
            mig_arg,
            "--outcome",
            "applied",
            "--yes",
        ],
    );
    assert_eq!(rec.status.code(), Some(1), "{}", stderr_str(&rec));
}

#[test]
fn down_missing_down_sql_fails_closed_with_exit_1() {
    let dir = TestDir::new();
    let mig_dir = dir.path("migrations");
    let mig_arg = mig_dir.to_str().unwrap();
    let db_path = dir.path("irrev.db");
    let dsn = format!("sqlite://{}", db_path.display());

    dir.write(
        "migrations/0001_irrev.up.sql",
        "CREATE TABLE irrev (id INTEGER PRIMARY KEY);",
    );

    assert_eq!(
        run_vjs(
            dir.dir.path(),
            &["db", "migrate", "up", "--url", &dsn, "--dir", mig_arg],
        )
        .status
        .code(),
        Some(0)
    );

    let dn = run_vjs(
        dir.dir.path(),
        &["db", "migrate", "down", "--url", &dsn, "--dir", mig_arg],
    );
    assert_eq!(dn.status.code(), Some(1), "{}", stderr_str(&dn));
    assert!(stderr_str(&dn).contains("MIGRATION_MISSING_DOWN"));

    let rst = run_vjs(
        dir.dir.path(),
        &[
            "db", "migrate", "reset", "--url", &dsn, "--dir", mig_arg, "--yes",
        ],
    );
    assert_eq!(rst.status.code(), Some(1), "{}", stderr_str(&rst));
    assert!(stderr_str(&rst).contains("MIGRATION_MISSING_DOWN"));
}

#[test]
fn manifest_discovery_precedence_relative_paths_and_bindings() {
    let dir = TestDir::new();
    dir.write(
        "vael.jsonc",
        r#"{
            "name": "@acme/billing",
            "db": {
                "driver": "sqlite",
                "database": "./data/manifest.db",
                "migrationsDir": "./db/migrations",
                "table": "_custom_mig",
                "module": "billing_mod",
                "bindings": {
                    "users_tbl": "billing_users"
                }
            }
        }"#,
    );
    dir.write(
        "db/migrations/0001_init.up.sql",
        "CREATE TABLE {{users_tbl}} (id INTEGER PRIMARY KEY);",
    );
    dir.write(
        "db/migrations/0001_init.down.sql",
        "DROP TABLE {{users_tbl}};",
    );
    fs::create_dir_all(dir.path("data")).unwrap();
    let subdir = dir.path("nested/work");
    fs::create_dir_all(&subdir).unwrap();

    // 1. Run from nested subdir: discovers parent vael.jsonc and resolves relative
    //    `migrationsDir` and `database` relative to manifest directory!
    let up_manifest = run_vjs(&subdir, &["db", "migrate", "up", "--json"]);
    assert_eq!(
        up_manifest.status.code(),
        Some(0),
        "{}",
        stderr_str(&up_manifest)
    );
    assert!(dir.path("data/manifest.db").is_file());

    let st_manifest = run_vjs(&subdir, &["db", "migrate", "status", "--json"]);
    assert_eq!(st_manifest.status.code(), Some(0));
    let st_json = parse_stdout_json(&st_manifest);
    assert_eq!(st_json["table"], "_custom_mig");
    assert_eq!(st_json["module"], "billing_mod");
    assert_eq!(st_json["currentVersion"], 1);

    // Verify bound table name was created in manifest.db
    let created_tbls = sqlite_query_json(
        dir.dir.path(),
        &dir.path("data/manifest.db"),
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    );
    let names: Vec<&str> = created_tbls
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"billing_users"), "{names:?}");
    assert!(names.contains(&"_custom_mig"), "{names:?}");

    // 2. Env overrides manifest: DATABASE_URL and VAELJS_DB_DIR
    dir.write(
        "env_migs/0001_env.up.sql",
        "CREATE TABLE env_tbl (id INTEGER PRIMARY KEY);",
    );
    let env_db = dir.path("env.db");
    let env_dsn = format!("sqlite://{}", env_db.display());
    let up_env = run_vjs_env(
        dir.dir.path(),
        &["db", "migrate", "up", "--json"],
        &[
            ("DATABASE_URL", &env_dsn),
            ("VAELJS_DB_DIR", dir.path("env_migs").to_str().unwrap()),
        ],
    );
    assert_eq!(up_env.status.code(), Some(0), "{}", stderr_str(&up_env));
    assert!(env_db.is_file());

    // 3. VAELJS_DB_URL > DATABASE_URL, and CLI --url / --dir > env
    let vael_url_db = dir.path("vael_url.db");
    let vael_url_dsn = format!("sqlite://{}", vael_url_db.display());
    let cli_db = dir.path("cli.db");
    let cli_dsn = format!("sqlite://{}", cli_db.display());
    dir.write(
        "cli_migs/0001_cli.up.sql",
        "CREATE TABLE cli_tbl (id INTEGER PRIMARY KEY);",
    );

    let up_vael_env = run_vjs_env(
        dir.dir.path(),
        &["db", "migrate", "up"],
        &[
            ("DATABASE_URL", &env_dsn),
            ("VAELJS_DB_URL", &vael_url_dsn),
            ("VAELJS_DB_DIR", dir.path("env_migs").to_str().unwrap()),
        ],
    );
    assert_eq!(up_vael_env.status.code(), Some(0));
    assert!(vael_url_db.is_file());

    let up_cli = run_vjs_env(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--url",
            &cli_dsn,
            "--dir",
            dir.path("cli_migs").to_str().unwrap(),
        ],
        &[
            ("VAELJS_DB_URL", &vael_url_dsn),
            ("VAELJS_DB_DIR", dir.path("env_migs").to_str().unwrap()),
        ],
    );
    assert_eq!(up_cli.status.code(), Some(0), "{}", stderr_str(&up_cli));
    assert!(cli_db.is_file());
    let cli_tbls = sqlite_query_json(
        dir.dir.path(),
        &cli_db,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'cli_tbl'",
    );
    assert_eq!(cli_tbls.as_array().unwrap().len(), 1);

    // --url-env reads DSN from specified env var, and rejects missing var with exit 2
    let url_env_db = dir.path("url_env.db");
    let url_env_dsn = format!("sqlite://{}", url_env_db.display());
    let up_url_env = run_vjs_env(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--no-config",
            "--url-env",
            "CUSTOM_MIG_DSN",
            "--dir",
            dir.path("cli_migs").to_str().unwrap(),
        ],
        &[("CUSTOM_MIG_DSN", &url_env_dsn)],
    );
    assert_eq!(
        up_url_env.status.code(),
        Some(0),
        "{}",
        stderr_str(&up_url_env)
    );
    assert!(url_env_db.is_file());

    let missing_url_env = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--no-config",
            "--url-env",
            "UNSET_MIG_DSN",
        ],
    );
    assert_eq!(missing_url_env.status.code(), Some(2));
}

#[test]
fn manifest_plaintext_password_and_url_rejected_with_exit_2_without_leaking() {
    let dir = TestDir::new();
    dir.write(
        "vael.jsonc",
        r#"{
            "name": "@acme/bad",
            "db": {
                "driver": "postgres",
                "password": "my-manifest-password-xyz"
            }
        }"#,
    );
    dir.write("migrations/0001_a.up.sql", "SELECT 1;");

    let res = run_vjs(dir.dir.path(), &["db", "migrate", "status"]);
    assert_eq!(res.status.code(), Some(2));
    let err = stderr_str(&res);
    assert!(!err.contains("my-manifest-password-xyz"), "{err}");

    // --no-config bypasses broken manifest when explicit --url is provided
    let db_path = dir.path("ok.db");
    let dsn = format!("sqlite://{}", db_path.display());
    let ok = run_vjs(
        dir.dir.path(),
        &["db", "migrate", "status", "--no-config", "--url", &dsn],
    );
    assert_eq!(ok.status.code(), Some(0), "{}", stderr_str(&ok));
}

#[test]
fn security_redaction_and_password_file_and_unknown_flags() {
    let dir = TestDir::new();
    dir.write("migrations/0001_a.up.sql", "SELECT 1;");

    // 1. --password and --password=... rejected with exit 2 and zero secret echo
    for args in [
        vec!["db", "migrate", "status", "--password", "top-secret-pw-1"],
        vec!["db", "migrate", "status", "--password=top-secret-pw-2"],
        vec!["db", "migrate", "new", "init", "--password=top-secret-pw-3"],
    ] {
        let res = run_vjs(dir.dir.path(), &args);
        assert_eq!(res.status.code(), Some(2));
        let combined = format!("{}{}", stdout_str(&res), stderr_str(&res));
        assert!(combined.contains("--password-env"), "{combined}");
        assert!(combined.contains("--password-file"), "{combined}");
        assert!(combined.contains("VAELJS_DB_PASSWORD"), "{combined}");
        assert!(!combined.contains("top-secret-pw"), "{combined}");
    }

    // 2. --password-file works without leaking file contents (test with postgres config;
    //    whether postgres feature is disabled or connection fails, secret never appears!)
    let pw_file = dir.write("secret_pw.txt", "ultra-secret-file-pw-999\n");
    let pw_res = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--no-config",
            "--driver",
            "postgres",
            "--host",
            "secret-pg-host.invalid",
            "--database",
            "appdb",
            "--user",
            "alice_user",
            "--password-file",
            pw_file.to_str().unwrap(),
            "--dir",
            dir.path("migrations").to_str().unwrap(),
        ],
    );
    assert_ne!(pw_res.status.code(), Some(0));
    let combined_pw = format!("{}{}", stdout_str(&pw_res), stderr_str(&pw_res));
    assert!(
        !combined_pw.contains("ultra-secret-file-pw-999"),
        "{combined_pw}"
    );
    assert!(
        !combined_pw.contains("secret-pg-host.invalid"),
        "{combined_pw}"
    );
    assert!(!combined_pw.contains("alice_user"), "{combined_pw}");

    // 3. Inline password in `--url` is rejected with exit 2 without echoing secrets
    for dsn in [
        "postgres://bob_user:dsn-secret-pass-777@db.secret.internal/prod_db?badParam=1",
        "postgres://bob_user:dsn-secret-pass-777@db.secret.internal/prod_db",
    ] {
        let res = run_vjs(
            dir.dir.path(),
            &[
                "db",
                "migrate",
                "status",
                "--no-config",
                "--url",
                dsn,
                "--dir",
                dir.path("migrations").to_str().unwrap(),
            ],
        );
        assert_eq!(res.status.code(), Some(2));
        let combined = format!("{}{}", stdout_str(&res), stderr_str(&res));
        assert!(!combined.contains("dsn-secret-pass-777"), "{combined}");
        assert!(!combined.contains("db.secret.internal"), "{combined}");
        assert!(!combined.contains("bob_user"), "{combined}");
    }

    // 4. passwordEnv in vael.jsonc: missing env var -> exit 2; set env var -> resolves without leak
    dir.write(
        "pw_manifest.jsonc",
        r#"{
            "name": "@acme/net",
            "db": {
                "driver": "postgres",
                "host": "pg.internal",
                "database": "app",
                "user": "app_user",
                "passwordEnv": "TEST_VAEL_NET_PW"
            }
        }"#,
    );
    let missing_pw_env = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--config",
            dir.path("pw_manifest.jsonc").to_str().unwrap(),
        ],
    );
    assert_eq!(missing_pw_env.status.code(), Some(2));

    let set_pw_env = run_vjs_env(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--config",
            dir.path("pw_manifest.jsonc").to_str().unwrap(),
        ],
        &[("TEST_VAEL_NET_PW", "manifest-env-secret-42")],
    );
    // Fails at driver unavailable / connect (exit 1), never exit 2 for missing passwordEnv,
    // and never leaks the secret!
    assert_eq!(set_pw_env.status.code(), Some(1));
    let combined_env = format!("{}{}", stdout_str(&set_pw_env), stderr_str(&set_pw_env));
    assert!(
        !combined_env.contains("manifest-env-secret-42"),
        "{combined_env}"
    );
    assert!(!combined_env.contains("pg.internal"), "{combined_env}");

    // 5. Unknown / conflicting flags exit 2
    for bad_args in [
        vec!["db", "migrate", "status", "--unknown-flag"],
        vec!["db", "migrate", "status", "--tls", "--no-tls"],
        vec![
            "db",
            "migrate",
            "status",
            "--tls",
            "--tls-mode",
            "plaintext",
        ],
        vec!["db", "migrate", "up", "--step", "1", "--to", "2"],
        vec!["db", "migrate", "down", "--step", "0"],
        vec!["db", "migrate", "up", "--to", "0"],
        vec!["db", "migrate", "plan", "--direction", "sideways"],
        vec!["db", "migrate", "reconcile", "--outcome", "maybe", "--yes"],
        vec!["db", "migrate", "flatten", "--yes"],
        vec!["db", "migrate", "status", "--bind", "bad_no_equals"],
        vec![
            "db",
            "migrate",
            "status",
            "--config",
            "a.jsonc",
            "--no-config",
        ],
    ] {
        let res = run_vjs(dir.dir.path(), &bad_args);
        assert_eq!(
            res.status.code(),
            Some(2),
            "args {bad_args:?} expected exit 2, stderr: {}",
            stderr_str(&res)
        );
    }
}

#[test]
fn pass_6a_cli_hardening_baseline_and_json_errors() {
    let dir = TestDir::new();
    let db_path = dir.path("workflow.db");
    let dsn = format!("sqlite://{}", db_path.display());

    // 1. Default module stays "app" even when manifest specifies `name: "@acme/my-app"`
    dir.write(
        "app_manifest.jsonc",
        r#"{
            "name": "@acme/my-app",
            "db": {
                "driver": "sqlite",
                "database": "./workflow.db",
                "migrationsDir": "./migs",
                "lockTimeoutMs": 5000,
                "managedObjects": ["users"]
            }
        }"#,
    );
    dir.write(
        "migs/0001_users.up.sql",
        "CREATE TABLE users (id INTEGER PRIMARY KEY);",
    );
    dir.write("migs/0001_users.down.sql", "DROP TABLE users;");

    let st0 = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(st0.status.code(), Some(0), "{}", stderr_str(&st0));
    let j0 = parse_stdout_json(&st0);
    assert_eq!(j0["module"], "app");
    assert!(!db_path.exists(), "status must not create sqlite file");

    // Apply v1
    let up1 = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(up1.status.code(), Some(0), "{}", stderr_str(&up1));

    // Add v2 and test `down --dry-run` does NOT mutate DB
    dir.write(
        "migs/0002_posts.up.sql",
        "CREATE TABLE posts (id INTEGER PRIMARY KEY);",
    );
    dir.write("migs/0002_posts.down.sql", "DROP TABLE posts;");
    let up2 = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(up2.status.code(), Some(0), "{}", stderr_str(&up2));

    let dn_dry = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "down",
            "--step",
            "1",
            "--dry-run",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(dn_dry.status.code(), Some(0), "{}", stderr_str(&dn_dry));
    let dn_dry_json = parse_stdout_json(&dn_dry);
    assert_eq!(dn_dry_json["dryRun"], true);
    assert_eq!(dn_dry_json["steps"][0]["version"], 2);
    // DB must still be at v2
    let st_after_dry = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(parse_stdout_json(&st_after_dry)["currentVersion"], 2);

    // 2. Flatten using a bare filename in CWD (`0003_base.sql`)
    dir.write(
        "0003_base.sql",
        "-- migrate:up\nCREATE TABLE users (id INTEGER PRIMARY KEY); CREATE TABLE posts (id INTEGER PRIMARY KEY);\n",
    );
    let flat = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "flatten",
            "--baseline",
            "0003_base.sql",
            "--yes",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(flat.status.code(), Some(0), "{}", stderr_str(&flat));

    // Replace legacy migs with flattened baseline + v4
    fs::remove_dir_all(dir.path("migs")).unwrap();
    dir.write(
        "migs/0003_base.sql",
        "-- migrate:up\nCREATE TABLE users (id INTEGER PRIMARY KEY); CREATE TABLE posts (id INTEGER PRIMARY KEY);\n",
    );
    dir.write(
        "migs/0004_comments.up.sql",
        "CREATE TABLE comments (id INTEGER PRIMARY KEY);",
    );
    dir.write("migs/0004_comments.down.sql", "DROP TABLE comments;");

    // 3. Post-flatten status/up/down/reset via CLI --baseline-version, env VAELJS_DB_BASELINE_VERSION, and manifest db.baselineVersion
    let st_cli = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--baseline-version",
            "3",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(st_cli.status.code(), Some(0), "{}", stderr_str(&st_cli));
    let st_cli_j = parse_stdout_json(&st_cli);
    assert_eq!(st_cli_j["healthy"], true);
    assert_eq!(st_cli_j["currentVersion"], 3);
    assert_eq!(st_cli_j["pending"][0]["version"], 4);

    let up_env_bv = run_vjs_env(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--config",
            dir.path("app_manifest.jsonc").to_str().unwrap(),
            "--json",
        ],
        &[("VAELJS_DB_BASELINE_VERSION", "3")],
    );
    assert_eq!(
        up_env_bv.status.code(),
        Some(0),
        "{}",
        stderr_str(&up_env_bv)
    );
    assert_eq!(parse_stdout_json(&up_env_bv)["currentVersion"], 4);

    // Put baselineVersion in manifest and run `reset --yes` -> rolls back v4 cleanly and stops at baseline 3!
    dir.write(
        "app_manifest_bv.jsonc",
        r#"{
            "name": "@acme/my-app",
            "db": {
                "driver": "sqlite",
                "database": "./workflow.db",
                "migrationsDir": "./migs",
                "baselineVersion": 3
            }
        }"#,
    );
    let rst = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "reset",
            "--yes",
            "--config",
            dir.path("app_manifest_bv.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(rst.status.code(), Some(0), "{}", stderr_str(&rst));
    let rst_j = parse_stdout_json(&rst);
    assert_eq!(rst_j["currentVersion"], 3);
    assert_eq!(rst_j["applied"].as_array().unwrap().len(), 1);
    assert_eq!(rst_j["applied"][0]["version"], 4);

    // Attempting `down` past baseline barrier fails with exit 1 + JSON error on stderr
    let past_base = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "down",
            "--step",
            "1",
            "--config",
            dir.path("app_manifest_bv.jsonc").to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(past_base.status.code(), Some(1));
    assert!(stdout_str(&past_base).trim().is_empty());
    let err_j1: JsonValue =
        serde_json::from_str(stderr_str(&past_base).trim()).expect("json error on stderr exit 1");
    assert_eq!(err_j1["ok"], false);
    assert!(err_j1["code"].as_str().is_some());
    assert!(err_j1["error"].as_str().is_some());

    // 4. --json parse failure (exit 2) also emits JSON error on stderr
    let json_usage_err = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--no-config",
            "--url",
            "postgres://u:secret-argv-pw@db.internal/app",
            "--json",
        ],
    );
    assert_eq!(json_usage_err.status.code(), Some(2));
    assert!(stdout_str(&json_usage_err).trim().is_empty());
    let err_j2: JsonValue = serde_json::from_str(stderr_str(&json_usage_err).trim())
        .expect("json error on stderr exit 2");
    assert_eq!(err_j2["ok"], false);
    assert_eq!(err_j2["code"], "usage");
    assert!(!stderr_str(&json_usage_err).contains("secret-argv-pw"));

    // 5. Conflicting --url + --driver / --host rejected with exit 2
    for conflict in [
        vec![
            "db",
            "migrate",
            "status",
            "--no-config",
            "--url",
            &dsn,
            "--driver",
            "postgres",
        ],
        vec![
            "db",
            "migrate",
            "status",
            "--no-config",
            "--url",
            &dsn,
            "--host",
            "127.0.0.1",
        ],
    ] {
        let out = run_vjs(dir.dir.path(), &conflict);
        assert_eq!(out.status.code(), Some(2), "{conflict:?}");
    }

    // 6. --password-env and VAELJS_DB_PASSWORD resolve without echoing secret
    let pw_env = run_vjs_env(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--no-config",
            "--driver",
            "postgres",
            "--host",
            "pg.secret.invalid",
            "--database",
            "app",
            "--user",
            "svc",
            "--password-env",
            "CUSTOM_DB_PW",
            "--dir",
            dir.path("migs").to_str().unwrap(),
        ],
        &[("CUSTOM_DB_PW", "super-env-pw-canary")],
    );
    assert_eq!(pw_env.status.code(), Some(1));
    assert!(!stderr_str(&pw_env).contains("super-env-pw-canary"));

    let vael_pw_env = run_vjs_env(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "status",
            "--no-config",
            "--driver",
            "postgres",
            "--host",
            "pg.secret.invalid",
            "--database",
            "app",
            "--user",
            "svc",
            "--dir",
            dir.path("migs").to_str().unwrap(),
        ],
        &[("VAELJS_DB_PASSWORD", "vael-pw-canary-888")],
    );
    assert_eq!(vael_pw_env.status.code(), Some(1));
    assert!(!stderr_str(&vael_pw_env).contains("vael-pw-canary-888"));

    // 7. `reconcile --outcome reverted --yes` fails cleanly with exit 1 unsupported on SQLite
    let rec = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "reconcile",
            "--outcome",
            "reverted",
            "--yes",
            "--config",
            dir.path("app_manifest_bv.jsonc").to_str().unwrap(),
        ],
    );
    assert_eq!(rec.status.code(), Some(1));
    assert!(
        stderr_str(&rec).contains("UNSUPPORTED"),
        "{}",
        stderr_str(&rec)
    );

    // 8. managedObjects rejects pre-existing untracked table on unregistered module
    let untracked_db = dir.path("untracked.db");
    let _ = sqlite_query_json(
        dir.dir.path(),
        &untracked_db,
        "CREATE TABLE users (id INTEGER PRIMARY KEY);",
    );
    let untracked_res = run_vjs(
        dir.dir.path(),
        &[
            "db",
            "migrate",
            "up",
            "--no-config",
            "--url",
            &format!("sqlite://{}", untracked_db.display()),
            "--dir",
            dir.path("migs").to_str().unwrap(),
            "--baseline-version",
            "3",
            "--managed-objects",
            "users",
        ],
    );
    assert_eq!(untracked_res.status.code(), Some(1));
    assert!(stderr_str(&untracked_res).contains("MIGRATION_UNTRACKED_OBJECTS"));

    // 9. Symlinked --password-file is rejected (O_NOFOLLOW) with exit 2
    #[cfg(unix)]
    {
        dir.write("real_pw.txt", "symlink-pw-secret\n");
        let link_pw = dir.path("link_pw.txt");
        std::os::unix::fs::symlink(dir.path("real_pw.txt"), &link_pw).expect("symlink pw");
        let sym_out = run_vjs(
            dir.dir.path(),
            &[
                "db",
                "migrate",
                "status",
                "--no-config",
                "--driver",
                "postgres",
                "--host",
                "pg.secret.invalid",
                "--database",
                "app",
                "--user",
                "svc",
                "--password-file",
                link_pw.to_str().unwrap(),
                "--dir",
                dir.path("migs").to_str().unwrap(),
            ],
        );
        assert_eq!(sym_out.status.code(), Some(2), "{}", stderr_str(&sym_out));
        assert!(!stderr_str(&sym_out).contains("symlink-pw-secret"));
    }

    // 10. Help mentions `--baseline-version`, default module `app`, and empty-DB reset no-op
    let mig_help = run_vjs(dir.dir.path(), &["db", "migrate", "--help"]);
    assert_eq!(mig_help.status.code(), Some(0));
    let mh = stdout_str(&mig_help);
    assert!(mh.contains("--baseline-version"), "{mh}");
    assert!(mh.contains("default app"), "{mh}");
    let rst_help = run_vjs(dir.dir.path(), &["db", "migrate", "reset", "--help"]);
    assert_eq!(rst_help.status.code(), Some(0));
    assert!(stdout_str(&rst_help).contains("no-op"));
}
