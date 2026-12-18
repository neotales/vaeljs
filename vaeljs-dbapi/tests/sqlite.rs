#![cfg(feature = "sqlite")]

use tempfile::TempDir;
use vaeljs_dbapi::{
    Db, DbConfig, ErrorKind, Param, Params, ProviderErrorKind, RowLimit, SqliteConfig,
    compile_with_unused_params,
};

fn config_json(directory: &TempDir, name: &str) -> String {
    let path = directory.path().join(name);
    serde_json::json!({
        "driver": "sqlite",
        "database": path.to_string_lossy(),
        "busy_timeout_ms": 2_000,
        "max_connections": 2,
    })
    .to_string()
}

async fn open(directory: &TempDir, name: &str) -> Db {
    Db::open_json(&config_json(directory, name))
        .await
        .expect("open sqlite")
}

async fn create_users(db: &Db) {
    db.execute(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        &Params::none(),
    )
    .await
    .expect("create table");
}

async fn count_users(db: &Db) -> i64 {
    let row = db
        .query_one("SELECT COUNT(*) AS total FROM users", &Params::none())
        .await
        .expect("count")
        .expect("one row");
    row.read::<i64>("total").expect("count value")
}

#[tokio::test]
async fn named_parameters_round_trip_through_real_sqlite() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "named.db").await;
    create_users(&db).await;

    let insert = Params::named([
        ("id", Param::I64(7)),
        ("name", Param::Text("Ada".to_owned())),
    ]);
    let affected = db
        .execute("INSERT INTO users (id, name) VALUES (@id, @name)", &insert)
        .await
        .expect("insert");
    assert_eq!(affected, 1);

    let rows = db
        .query(
            "SELECT id, name FROM users WHERE name = @name",
            &Params::named([("name", Param::Text("Ada".to_owned()))]),
        )
        .await
        .expect("select");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].read::<i64>("id").expect("id"), 7);
    assert_eq!(rows[0].read::<String>("name").expect("name"), "Ada");
}

#[tokio::test]
async fn repeated_named_parameters_bind_each_occurrence_for_sqlite() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "repeated.db").await;
    create_users(&db).await;

    db.execute(
        "INSERT INTO users (id, name) VALUES (@id, @name)",
        &Params::named([
            ("id", Param::I64(1)),
            ("name", Param::Text("Ada".to_owned())),
        ]),
    )
    .await
    .expect("insert");

    let row = db
        .query_one(
            "SELECT id + id AS doubled FROM users WHERE id = @id OR id = @id",
            &Params::named([("id", Param::I64(1))]),
        )
        .await
        .expect("select")
        .expect("row");
    assert_eq!(row.read::<i64>("doubled").expect("doubled"), 2);
}

#[tokio::test]
async fn positional_parameters_round_trip_through_real_sqlite() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "positional.db").await;
    create_users(&db).await;

    db.execute(
        "INSERT INTO users (id, name) VALUES (?, ?)",
        &Params::positional([Param::I64(11), Param::Text("Grace".to_owned())]),
    )
    .await
    .expect("insert");

    let row = db
        .query_one(
            "SELECT name FROM users WHERE id = ?",
            &Params::positional([Param::I64(11)]),
        )
        .await
        .expect("select")
        .expect("row");
    assert_eq!(row.read::<String>("name").expect("name"), "Grace");
}

#[tokio::test]
async fn injection_shaped_text_stays_bound_and_cannot_change_the_statement() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "injection.db").await;
    create_users(&db).await;

    let payload = "'; DROP TABLE users; --";
    db.execute(
        "INSERT INTO users (id, name) VALUES (@id, @name)",
        &Params::named([
            ("id", Param::I64(1)),
            ("name", Param::Text(payload.to_owned())),
        ]),
    )
    .await
    .expect("insert");

    let row = db
        .query_one(
            "SELECT name FROM users WHERE id = @id",
            &Params::named([("id", Param::I64(1))]),
        )
        .await
        .expect("select")
        .expect("row");
    assert_eq!(row.read::<String>("name").expect("name"), payload);
    assert_eq!(count_users(&db).await, 1);
}

#[tokio::test]
async fn transaction_commit_is_visible_to_later_pool_queries() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "commit.db").await;
    create_users(&db).await;

    let mut connection = db.connection().await.expect("connection");
    let mut transaction = connection.begin().await.expect("begin");
    transaction
        .execute(
            "INSERT INTO users (id, name) VALUES (@id, @name)",
            &Params::named([
                ("id", Param::I64(3)),
                ("name", Param::Text("Linus".to_owned())),
            ]),
        )
        .await
        .expect("insert");
    transaction.commit().await.expect("commit");

    assert_eq!(count_users(&db).await, 1);
}

#[tokio::test]
async fn transaction_rollback_discards_the_change() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "rollback.db").await;
    create_users(&db).await;

    let mut connection = db.connection().await.expect("connection");
    let mut transaction = connection.begin().await.expect("begin");
    transaction
        .execute(
            "INSERT INTO users (id, name) VALUES (@id, @name)",
            &Params::named([
                ("id", Param::I64(4)),
                ("name", Param::Text("Barbara".to_owned())),
            ]),
        )
        .await
        .expect("insert");
    transaction.rollback().await.expect("rollback");

    assert_eq!(count_users(&db).await, 0);
}

#[tokio::test]
async fn nested_savepoints_release_outer_allows_commit_on_memory_sqlite() {
    // Regression: `SAVEPOINT a; SAVEPOINT b; RELEASE SAVEPOINT a; COMMIT`
    // must succeed on the in-memory SQLite provider. SQLite's RELEASE of
    // the outer savepoint implicitly releases the nested `b` too, so the
    // transaction must not be rejected as savepoints-pending (the old
    // bare depth counter decremented by only one and poisoned COMMIT).
    let mem = Db::open(&DbConfig::sqlite(
        SqliteConfig::new(":memory:").with_max_connections(1),
    ))
    .await
    .expect("open :memory:");
    mem.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)", &Params::none())
        .await
        .expect("create table");

    let mut connection = mem.connection().await.expect("connection");
    let mut tx = connection.begin().await.expect("begin");
    tx.execute("INSERT INTO t (id) VALUES (1)", &Params::none())
        .await
        .expect("insert 1");
    tx.savepoint("a").await.expect("savepoint a");
    tx.execute("INSERT INTO t (id) VALUES (2)", &Params::none())
        .await
        .expect("insert 2");
    tx.savepoint("b").await.expect("savepoint b");
    tx.execute("INSERT INTO t (id) VALUES (3)", &Params::none())
        .await
        .expect("insert 3");
    tx.release_savepoint("a")
        .await
        .expect("release outer savepoint a (implicitly releases b)");
    tx.commit()
        .await
        .expect("commit after releasing outer savepoint must succeed");
    // Release the single in-memory session before the pool query below
    // (the held connection owns the pool's only session).
    drop(connection);

    let row = mem
        .query_one("SELECT COUNT(*) AS n FROM t", &Params::none())
        .await
        .expect("count")
        .expect("one row");
    assert_eq!(row.read::<i64>("n").expect("count value"), 3);

    // `ROLLBACK TO SAVEPOINT a` discards everything after `a`
    // (inserts 5 and 6, plus inner `b`) but keeps `a` itself active
    // until `a` is released; insert 4 (before `a`) survives.
    let mut connection = mem.connection().await.expect("connection 2");
    let mut tx = connection.begin().await.expect("begin 2");
    tx.execute("INSERT INTO t (id) VALUES (4)", &Params::none())
        .await
        .expect("insert 4");
    tx.savepoint("a").await.expect("savepoint a");
    tx.execute("INSERT INTO t (id) VALUES (5)", &Params::none())
        .await
        .expect("insert 5");
    tx.savepoint("b").await.expect("savepoint b");
    tx.execute("INSERT INTO t (id) VALUES (6)", &Params::none())
        .await
        .expect("insert 6");
    tx.rollback_to_savepoint("a")
        .await
        .expect("rollback to a discards b and inserts 5,6");
    tx.release_savepoint("a").await.expect("release a");
    tx.commit().await.expect("commit 2");
    drop(connection);

    let row = mem
        .query_one("SELECT COUNT(*) AS n FROM t", &Params::none())
        .await
        .expect("count 2")
        .expect("one row");
    assert_eq!(row.read::<i64>("n").expect("count value"), 4);
}

#[tokio::test]
async fn failed_statement_does_not_hide_the_constraint_or_corrupt_the_pool() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "failure.db").await;
    create_users(&db).await;

    let mut connection = db.connection().await.expect("connection");
    let mut transaction = connection.begin().await.expect("begin");
    transaction
        .execute(
            "INSERT INTO users (id, name) VALUES (1, 'Ada')",
            &Params::none(),
        )
        .await
        .expect("first insert");
    let error = transaction
        .execute(
            "INSERT INTO users (id, name) VALUES (1, 'Grace')",
            &Params::none(),
        )
        .await
        .expect_err("duplicate key");
    assert_eq!(error.kind(), ErrorKind::Database);
    assert_eq!(error.database_kind(), Some(ProviderErrorKind::Constraint));
    drop(transaction);
    drop(connection);

    assert_eq!(count_users(&db).await, 0);
}

#[tokio::test]
async fn null_bool_float_and_bytes_round_trip() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "types.db").await;
    db.execute(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, flag INTEGER, score REAL, body BLOB, note TEXT)",
        &Params::none(),
    )
    .await
    .expect("create table");

    let body = vec![0_u8, 1, 127, 255];
    db.execute(
        "INSERT INTO items (id, flag, score, body, note) VALUES (@id, @flag, @score, @body, @note)",
        &Params::named([
            ("id", Param::I64(1)),
            ("flag", Param::Bool(true)),
            ("score", Param::F64(1.5)),
            ("body", Param::Bytes(body.clone())),
            ("note", Param::Null),
        ]),
    )
    .await
    .expect("insert");

    let row = db
        .query_one(
            "SELECT flag, score, body, note FROM items WHERE id = @id",
            &Params::named([("id", Param::I64(1))]),
        )
        .await
        .expect("select")
        .expect("row");
    assert_eq!(row.read::<i64>("flag").expect("flag"), 1);
    assert_eq!(row.read::<f64>("score").expect("score"), 1.5);
    assert_eq!(row.read::<Vec<u8>>("body").expect("body"), body);
    assert_eq!(row.read::<Option<String>>("note").expect("note"), None);
}

#[tokio::test]
async fn separate_temp_databases_are_isolated() {
    let first_directory = TempDir::new().expect("first dir");
    let second_directory = TempDir::new().expect("second dir");
    let first = open(&first_directory, "first.db").await;
    let second = open(&second_directory, "second.db").await;
    create_users(&first).await;
    create_users(&second).await;

    first
        .execute(
            "INSERT INTO users (id, name) VALUES (1, 'Ada')",
            &Params::none(),
        )
        .await
        .expect("insert");
    assert_eq!(count_users(&first).await, 1);
    assert_eq!(count_users(&second).await, 0);
}

#[tokio::test]
async fn query_limit_fails_instead_of_truncating() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "limit.db").await;
    create_users(&db).await;
    for id in 1..=3 {
        db.execute(
            "INSERT INTO users (id, name) VALUES (@id, @name)",
            &Params::named([
                ("id", Param::I64(id)),
                ("name", Param::Text(format!("user-{id}"))),
            ]),
        )
        .await
        .expect("insert");
    }

    let limit = RowLimit::new(2, 4_096).expect("limit");
    let error = db
        .query_with_limit("SELECT id FROM users ORDER BY id", &Params::none(), limit)
        .await
        .expect_err("over limit");
    assert_eq!(error.kind(), ErrorKind::Database);
    assert_eq!(error.database_kind(), Some(ProviderErrorKind::Overflow));
}

#[tokio::test]
async fn query_one_rejects_more_than_one_row() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "one.db").await;
    create_users(&db).await;
    db.execute(
        "INSERT INTO users (id, name) VALUES (1, 'Ada'), (2, 'Grace')",
        &Params::none(),
    )
    .await
    .expect("insert");

    let error = db
        .query_one("SELECT id FROM users", &Params::none())
        .await
        .expect_err("two rows");
    assert_eq!(error.kind(), ErrorKind::Cardinality);
}

#[tokio::test]
async fn provider_error_text_does_not_leak_sql_or_paths() {
    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "provider-error.db").await;
    let error = db
        .execute("SELEC definitely_not_valid", &Params::none())
        .await
        .expect_err("syntax error");
    assert_eq!(error.kind(), ErrorKind::Database);
    let text = format!("{error} {error:?}");
    assert!(!text.contains("SELEC"));
    assert!(!text.contains("provider-error.db"));
}

#[tokio::test]
async fn wal_concurrent_readers_writers_and_busy_contention() {
    use std::sync::Arc;
    use std::time::Duration;

    let directory = TempDir::new().expect("temp dir");
    let path = directory.path().join("wal-concurrency.db");
    let cfg = serde_json::json!({
        "driver": "sqlite",
        "database": path.to_string_lossy(),
        "busy_timeout_ms": 10_000,
        "max_connections": 4,
    })
    .to_string();
    let db = Arc::new(Db::open_json(&cfg).await.expect("open wal pool"));

    let mode = db
        .query_one("PRAGMA journal_mode = WAL", &Params::none())
        .await
        .expect("enable wal")
        .expect("wal row");
    assert_eq!(
        mode.read::<String>("journal_mode").expect("journal_mode"),
        "wal"
    );

    db.execute(
        "CREATE TABLE events (id INTEGER PRIMARY KEY, worker INTEGER NOT NULL, seq INTEGER NOT NULL)",
        &Params::none(),
    )
    .await
    .expect("create events");

    let mut handles = Vec::new();
    for worker in 0_i64..4 {
        let pool = Arc::clone(&db);
        handles.push(tokio::spawn(async move {
            for seq in 0_i64..25 {
                let id = worker * 100 + seq;
                pool.execute(
                    "INSERT INTO events (id, worker, seq) VALUES (@id, @worker, @seq)",
                    &Params::named([
                        ("id", Param::I64(id)),
                        ("worker", Param::I64(worker)),
                        ("seq", Param::I64(seq)),
                    ]),
                )
                .await
                .expect("concurrent wal insert");
            }
        }));
    }
    for _ in 0..4 {
        let pool = Arc::clone(&db);
        handles.push(tokio::spawn(async move {
            for _ in 0..20 {
                let row = pool
                    .query_one("SELECT COUNT(*) AS total FROM events", &Params::none())
                    .await
                    .expect("concurrent wal read")
                    .expect("count row");
                let total = row.read::<i64>("total").expect("total");
                assert!((0..=100).contains(&total));
                tokio::task::yield_now().await;
            }
        }));
    }
    for h in handles {
        h.await.expect("worker task");
    }

    let final_row = db
        .query_one("SELECT COUNT(*) AS total FROM events", &Params::none())
        .await
        .expect("final count")
        .expect("row");
    assert_eq!(final_row.read::<i64>("total").expect("total"), 100);

    // Verify SQLITE_BUSY handling and WAL snapshot reads under an active write lock.
    let short_cfg = serde_json::json!({
        "driver": "sqlite",
        "database": path.to_string_lossy(),
        "busy_timeout_ms": 25,
        "max_connections": 1,
    })
    .to_string();
    let db_short = Db::open_json(&short_cfg).await.expect("open short timeout");

    let mut conn1 = db.connection().await.expect("conn1");
    let mut tx1 = conn1.begin().await.expect("begin tx1");
    tx1.execute(
        "INSERT INTO events (id, worker, seq) VALUES (999, 9, 9)",
        &Params::none(),
    )
    .await
    .expect("tx1 insert");

    // WAL readers do not block on an active writer and see the committed snapshot.
    let snap = db_short
        .query_one("SELECT COUNT(*) AS total FROM events", &Params::none())
        .await
        .expect("wal snapshot read during active tx")
        .expect("row");
    assert_eq!(snap.read::<i64>("total").expect("total"), 100);

    // Concurrent writer hits SQLITE_BUSY after busy_timeout_ms expires.
    let busy_err = db_short
        .execute(
            "INSERT INTO events (id, worker, seq) VALUES (1000, 10, 10)",
            &Params::none(),
        )
        .await
        .expect_err("expected SQLITE_BUSY while tx1 holds write lock");
    assert_eq!(busy_err.kind(), ErrorKind::Database);
    assert_eq!(busy_err.database_kind(), Some(ProviderErrorKind::Busy));

    tx1.commit().await.expect("commit tx1");
    drop(conn1);

    // Pool recovers immediately once write lock is released.
    tokio::time::sleep(Duration::from_millis(5)).await;
    db_short
        .execute(
            "INSERT INTO events (id, worker, seq) VALUES (1000, 10, 10)",
            &Params::none(),
        )
        .await
        .expect("insert after lock release");
    let after_row = db
        .query_one("SELECT COUNT(*) AS total FROM events", &Params::none())
        .await
        .expect("after count")
        .expect("row");
    assert_eq!(after_row.read::<i64>("total").expect("total"), 102);
}

#[tokio::test]
async fn pool_saturation_contention_and_recovery() {
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::oneshot;

    let directory = TempDir::new().expect("temp dir");
    let db = Arc::new(open(&directory, "saturated.db").await);
    db.query_one("PRAGMA journal_mode = WAL", &Params::none())
        .await
        .expect("wal");
    create_users(&db).await;

    // `open()` sets max_connections: 2. Hold both connections simultaneously.
    let c1 = db.connection().await.expect("c1");
    let mut c2 = db.connection().await.expect("c2");

    let (tx, mut rx) = oneshot::channel();
    let pool_for_waiter = Arc::clone(&db);
    let waiter = tokio::spawn(async move {
        let mut conn = pool_for_waiter
            .connection()
            .await
            .expect("waiter acquires connection");
        conn.execute(
            "INSERT INTO users (id, name) VALUES (1, 'Unblocked')",
            &Params::none(),
        )
        .await
        .expect("waiter insert");
        let _ = tx.send(());
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)),
        "pool waiter must stay blocked while max_connections=2 are held"
    );

    // Releasing c1 unblocks the waiter immediately.
    drop(c1);
    tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .expect("waiter timed out after c1 release")
        .expect("waiter channel");
    waiter.await.expect("waiter task");

    // Trigger a constraint failure inside a transaction on c2 and drop both,
    // verifying the pool replaces the invalidated connection cleanly.
    {
        let mut tx2 = c2.begin().await.expect("begin tx2");
        let err = tx2
            .execute(
                "INSERT INTO users (id, name) VALUES (1, 'Duplicate')",
                &Params::none(),
            )
            .await
            .expect_err("duplicate primary key");
        assert_eq!(err.database_kind(), Some(ProviderErrorKind::Constraint));
    }
    drop(c2);

    // Full capacity (2 concurrent connections) is usable again.
    let mut r1 = db.connection().await.expect("recovered conn 1");
    let mut r2 = db.connection().await.expect("recovered conn 2");
    let n1 = r1
        .query_one("SELECT COUNT(*) AS total FROM users", &Params::none())
        .await
        .expect("r1 query")
        .expect("row")
        .read::<i64>("total")
        .expect("total");
    let n2 = r2
        .query_one("SELECT COUNT(*) AS total FROM users", &Params::none())
        .await
        .expect("r2 query")
        .expect("row")
        .read::<i64>("total")
        .expect("total");
    assert_eq!(n1, 1);
    assert_eq!(n2, 1);
}

#[tokio::test]
async fn abrupt_transaction_drop_rolls_back_and_preserves_committed_rows() {
    let directory = TempDir::new().expect("temp dir");
    {
        let db = open(&directory, "durability.db").await;
        db.query_one("PRAGMA journal_mode = WAL", &Params::none())
            .await
            .expect("wal");
        db.execute("PRAGMA synchronous = FULL", &Params::none())
            .await
            .expect("sync full");
        create_users(&db).await;

        // 1. Committed baseline row.
        let mut conn1 = db.connection().await.expect("conn1");
        let mut tx1 = conn1.begin().await.expect("begin tx1");
        tx1.execute(
            "INSERT INTO users (id, name) VALUES (1, 'Committed')",
            &Params::none(),
        )
        .await
        .expect("insert committed");
        tx1.commit().await.expect("commit tx1");
        drop(conn1);

        // 2. Uncommitted transaction dropped abruptly without commit or rollback.
        let mut conn2 = db.connection().await.expect("conn2");
        let mut tx2 = conn2.begin().await.expect("begin tx2");
        tx2.execute(
            "INSERT INTO users (id, name) VALUES (2, 'AbruptDrop')",
            &Params::none(),
        )
        .await
        .expect("insert abrupt");
        drop(tx2);
        drop(conn2);

        // 3. Explicit rollback.
        let mut conn3 = db.connection().await.expect("conn3");
        let mut tx3 = conn3.begin().await.expect("begin tx3");
        tx3.execute(
            "INSERT INTO users (id, name) VALUES (3, 'ExplicitRollback')",
            &Params::none(),
        )
        .await
        .expect("insert rollback");
        tx3.rollback().await.expect("rollback tx3");
        drop(conn3);
    }

    // Reopen fresh pool from disk and verify durability + integrity.
    let reopened = open(&directory, "durability.db").await;
    let check = reopened
        .query_one("PRAGMA integrity_check", &Params::none())
        .await
        .expect("integrity check")
        .expect("row");
    assert_eq!(
        check
            .read::<String>("integrity_check")
            .expect("integrity text"),
        "ok"
    );

    let rows = reopened
        .query(
            "SELECT id, name FROM users ORDER BY id ASC",
            &Params::none(),
        )
        .await
        .expect("select rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].read::<i64>("id").expect("id"), 1);
    assert_eq!(rows[0].read::<String>("name").expect("name"), "Committed");

    reopened
        .execute(
            "INSERT INTO users (id, name) VALUES (4, 'AfterRecovery')",
            &Params::none(),
        )
        .await
        .expect("insert after recovery");
    assert_eq!(count_users(&reopened).await, 2);
}

#[tokio::test]
async fn phase2_query_ast_and_transaction_savepoints_work_on_sqlite() {
    use vaeljs_dbapi::query::prelude::col;
    use vaeljs_dbapi::query::{Delete, Insert, Select, Update};
    use vaeljs_dbapi::{InvalidArgumentReason, ProviderDialect};

    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "ast_sp.db").await;
    assert_eq!(db.provider_dialect(), ProviderDialect::Sqlite);
    create_users(&db).await;

    let ins = Insert::into("users")
        .set("id", 1_i64)
        .set("name", "Ada")
        .to_owned();
    let built = db.render_query(&ins).expect("render insert");
    assert!(built.sql().contains("INSERT INTO"));
    assert_eq!(
        db.execute_query(&ins, None).await.expect("execute_query"),
        1
    );

    let sel = Select::new()
        .from("users")
        .columns(["id", "name"])
        .expect("columns")
        .where_expr(col("id").eq(1_i64))
        .to_owned();
    let row = db
        .query_one_ast(&sel, RowLimit::default(), None)
        .await
        .expect("query_one_ast")
        .expect("one row");
    assert_eq!(row.read::<String>("name").expect("name"), "Ada");

    // Unfiltered update fails closed with MissingWhereClause reason.
    let bad_upd = Update::table("users").set("name", "Nope").to_owned();
    let err = db
        .execute_query(&bad_upd, None)
        .await
        .expect_err("unfiltered update must fail");
    assert_eq!(err.kind(), ErrorKind::Database);
    assert_eq!(
        err.database_kind(),
        Some(ProviderErrorKind::InvalidArgument)
    );
    assert_eq!(
        err.reason(),
        Some(InvalidArgumentReason::MissingWhereClause)
    );

    // Transaction savepoints: insert, savepoint, insert+rollback_to_savepoint, release, commit.
    let mut conn = db.connection().await.expect("conn");
    let mut tx = conn.begin().await.expect("begin");
    tx.execute_query(
        &Insert::into("users").set("id", 2_i64).set("name", "Grace"),
        None,
    )
    .await
    .expect("tx insert 2");
    tx.savepoint("sp1").await.expect("savepoint");
    tx.execute_query(
        &Insert::into("users").set("id", 3_i64).set("name", "Temp"),
        None,
    )
    .await
    .expect("tx insert 3");
    tx.rollback_to_savepoint("sp1").await.expect("rollback sp1");
    tx.release_savepoint("sp1").await.expect("release sp1");
    tx.commit().await.expect("commit");

    let list = Select::new()
        .from("users")
        .columns(["id", "name"])
        .expect("columns")
        .order_asc("id");
    let rows = db
        .query_ast(&list, RowLimit::default(), None)
        .await
        .expect("query_ast");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].read::<i64>("id").expect("id"), 1);
    assert_eq!(rows[1].read::<i64>("id").expect("id"), 2);

    let del = Delete::from("users")
        .where_expr(col("id").eq(2_i64))
        .to_owned();
    assert_eq!(db.execute_query(&del, None).await.expect("delete ast"), 1);
    assert_eq!(count_users(&db).await, 1);
}

#[tokio::test]
async fn in_memory_sqlite_survives_syntax_and_constraint_errors() {
    use vaeljs_dbapi::{DbConfig, SqliteConfig};

    let mem = Db::open(&DbConfig::sqlite(
        SqliteConfig::new(":memory:").with_max_connections(1),
    ))
    .await
    .expect("open :memory:");
    mem.execute(
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)",
        &Params::none(),
    )
    .await
    .expect("create table");
    mem.execute(
        "INSERT INTO notes (id, body) VALUES (1, 'keep me')",
        &Params::none(),
    )
    .await
    .expect("insert 1");

    let syntax_err = mem
        .execute("THIS IS NOT SQL", &Params::none())
        .await
        .expect_err("syntax error");
    assert_eq!(syntax_err.kind(), ErrorKind::Database);

    let constraint_err = mem
        .execute(
            "INSERT INTO notes (id, body) VALUES (1, 'duplicate')",
            &Params::none(),
        )
        .await
        .expect_err("pk violation");
    assert_eq!(constraint_err.kind(), ErrorKind::Database);
    assert_eq!(
        constraint_err.database_kind(),
        Some(ProviderErrorKind::Constraint)
    );

    let row = mem
        .query_one("SELECT body FROM notes WHERE id = 1", &Params::none())
        .await
        .expect("table and row must survive errors")
        .expect("row");
    assert_eq!(row.read::<String>("body").expect("body"), "keep me");
    mem.close().await;
}

#[tokio::test]
async fn ast_single_row_queries_clamp_limit_on_large_tables_without_overflow() {
    use vaeljs_dbapi::query::Select;
    use vaeljs_dbapi::query::prelude::col;

    let directory = TempDir::new().expect("temp dir");
    let db = open(&directory, "large_clamp.db").await;
    db.execute("CREATE TABLE big (id INTEGER PRIMARY KEY)", &Params::none())
        .await
        .expect("create big");
    db.execute(
        "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM cnt WHERE x < 1200) \
         INSERT INTO big (id) SELECT x FROM cnt",
        &Params::none(),
    )
    .await
    .expect("seed 1200 rows");

    let sel = Select::new()
        .from("big")
        .columns(["id"])
        .expect("columns")
        .order_asc("id");

    // Default RowLimit has max_rows = 1000, so without backend LIMIT clamping this would Overflow.
    let first = db
        .query_first_ast(&sel, RowLimit::default(), None)
        .await
        .expect("query_first_ast must clamp to LIMIT 1")
        .expect("first row");
    assert_eq!(first.read::<i64>("id").expect("id"), 1);

    let err_one = db
        .query_one_ast(&sel, RowLimit::default(), None)
        .await
        .expect_err("query_one_ast on 1200 rows must return Cardinality, not Overflow");
    assert_eq!(err_one.kind(), ErrorKind::Cardinality);

    let err_strict = db
        .query_strict_one_ast(&sel, RowLimit::default(), None)
        .await
        .expect_err("query_strict_one_ast on 1200 rows must return TooManyRows, not Overflow");
    assert_eq!(err_strict.kind(), ErrorKind::Database);
    assert_eq!(
        err_strict.database_kind(),
        Some(ProviderErrorKind::TooManyRows)
    );

    let single_sel = Select::new()
        .from("big")
        .columns(["id"])
        .expect("columns")
        .where_expr(col("id").eq(42_i64))
        .to_owned();
    let one = db
        .query_strict_one_ast(&single_sel, RowLimit::default(), None)
        .await
        .expect("single matching row");
    assert_eq!(one.read::<i64>("id").expect("id"), 42);
}

async fn open_memory() -> Db {
    let cfg = DbConfig::sqlite(SqliteConfig::new(":memory:").with_max_connections(1));
    Db::open(&cfg).await.expect("open :memory:")
}

// DB-07: a caught statement-local constraint violation must not poison the
// in-memory transaction; earlier work in the transaction still commits.
#[tokio::test]
async fn memory_transaction_survives_caught_constraint_error() {
    let db = open_memory().await;
    db.execute(
        "CREATE TABLE t (id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL)",
        &Params::none(),
    )
    .await
    .expect("create");
    db.execute(
        "INSERT INTO t (id, email) VALUES (1, 'a@x')",
        &Params::none(),
    )
    .await
    .expect("seed");

    let mut connection = db.connection().await.expect("connection");
    let mut tx = connection.begin().await.expect("begin");
    let err = tx
        .execute(
            "INSERT INTO t (id, email) VALUES (2, 'a@x')",
            &Params::none(),
        )
        .await
        .expect_err("duplicate email");
    assert_eq!(err.database_kind(), Some(ProviderErrorKind::Constraint));
    tx.execute(
        "INSERT INTO t (id, email) VALUES (3, 'b@x')",
        &Params::none(),
    )
    .await
    .expect("tx stays usable after caught constraint error");
    tx.commit().await.expect("commit after caught error");
    // Release the single in-memory session before the pool query below,
    // otherwise the pool acquire waits on the still-held connection.
    drop(connection);

    let rows = db
        .query("SELECT id FROM t ORDER BY id", &Params::none())
        .await
        .expect("query");
    assert_eq!(rows.len(), 2);
}

// DB-09: execute() on a read-only statement is InvalidArgument (the caller
// should have used query()), while a writing RETURNING statement keeps the
// conservative WriteOutcomeUnknown classification.
#[tokio::test]
async fn memory_execute_on_readonly_statement_is_invalid_argument() {
    let db = open_memory().await;
    db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)", &Params::none())
        .await
        .expect("create");

    for sql in [
        "SELECT 1",
        "PRAGMA foreign_keys",
        "WITH x AS (SELECT 1 AS v) SELECT * FROM x",
    ] {
        let err = db
            .execute(sql, &Params::none())
            .await
            .expect_err("execute on read-only statement");
        assert_eq!(
            err.database_kind(),
            Some(ProviderErrorKind::InvalidArgument),
            "{sql} must map to InvalidArgument, got {:?}",
            err.database_kind()
        );
    }

    let err = db
        .execute(
            "INSERT INTO t (id) VALUES (1) RETURNING id",
            &Params::none(),
        )
        .await
        .expect_err("execute on RETURNING write");
    assert_eq!(
        err.database_kind(),
        Some(ProviderErrorKind::WriteOutcomeUnknown)
    );
    let rows = db
        .query("SELECT id FROM t", &Params::none())
        .await
        .expect("returning insert applied");
    assert_eq!(rows.len(), 1);
}

// DB-15: unused parameters are strict by default and ignorable on request;
// missing parameters always fail.
#[tokio::test]
async fn unused_params_opt_out_ignores_extras_but_not_missing() {
    let db = open_memory().await;
    db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)", &Params::none())
        .await
        .expect("create");
    db.execute("INSERT INTO t (id) VALUES (1)", &Params::none())
        .await
        .expect("seed");

    let named = Params::named([("id", Param::I64(1)), ("extra", Param::I64(2))]);
    let err = db
        .query("SELECT id FROM t WHERE id = @id", &named)
        .await
        .expect_err("strict unused named");
    assert_eq!(err.kind(), ErrorKind::Parameter);

    let rows = db
        .query_with_unused_params(
            "SELECT id FROM t WHERE id = @id",
            &named,
            RowLimit::default(),
            None,
            true,
        )
        .await
        .expect("ignored unused named");
    assert_eq!(rows.len(), 1);

    let positional = Params::positional([Param::I64(1), Param::I64(2)]);
    let affected = db
        .execute_with_unused_params("UPDATE t SET id = id WHERE id = ?", &positional, None, true)
        .await
        .expect("ignored unused positional");
    assert_eq!(affected, 1);

    let missing = Params::named([("other", Param::I64(1))]);
    let err = db
        .query_with_unused_params(
            "SELECT id FROM t WHERE id = @id",
            &missing,
            RowLimit::default(),
            None,
            true,
        )
        .await
        .expect_err("missing still fails with ignore");
    assert_eq!(err.kind(), ErrorKind::Parameter);

    // The public compiler entry point exposes the same switch.
    let compiled =
        compile_with_unused_params("SELECT @id", &named, vaeljs_dbapi::Dialect::Sqlite, true)
            .expect("compile with ignore");
    assert_eq!(compiled.parameters().len(), 1);
}

// R2-1: a failed statement inside a transaction must not leave partial
// writes behind. `INSERT OR FAIL` inserts row 2 before hitting the
// duplicate on row 1; the implicit per-statement savepoint rolls row 2 back.
#[tokio::test]
async fn memory_on_conflict_fail_partial_write_is_rolled_back() {
    let db = open_memory().await;
    db.execute(
        "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)",
        &Params::none(),
    )
    .await
    .expect("create");
    db.execute("INSERT INTO t (id, v) VALUES (1, 'seed')", &Params::none())
        .await
        .expect("seed");

    let mut connection = db.connection().await.expect("connection");
    let mut tx = connection.begin().await.expect("begin");
    let err = tx
        .execute(
            "INSERT OR FAIL INTO t (id, v) VALUES (2, 'partial'), (1, 'dup')",
            &Params::none(),
        )
        .await
        .expect_err("on conflict fail");
    assert_eq!(err.database_kind(), Some(ProviderErrorKind::Constraint));
    tx.execute("INSERT INTO t (id, v) VALUES (4, 'ok')", &Params::none())
        .await
        .expect("tx stays usable after caught conflict");
    tx.commit().await.expect("commit");
    drop(connection);

    let rows = db
        .query("SELECT id FROM t ORDER BY id", &Params::none())
        .await
        .expect("query");
    let ids: Vec<i64> = rows
        .iter()
        .map(|r| r.read::<i64>("id").expect("id"))
        .collect();
    assert_eq!(
        ids,
        vec![1, 4],
        "partial ON CONFLICT FAIL write must be rolled back"
    );
}

// R2-1: `RETURNING` exceeding the row limit applies partial writes in the
// worker before the overflow is detected; the statement savepoint must
// roll them back so they can never commit.
#[tokio::test]
async fn memory_returning_overflow_partial_write_is_rolled_back() {
    let db = open_memory().await;
    db.execute(
        "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)",
        &Params::none(),
    )
    .await
    .expect("create");
    db.execute("INSERT INTO t (id, v) VALUES (1, 'seed')", &Params::none())
        .await
        .expect("seed");

    let mut connection = db.connection().await.expect("connection");
    let mut tx = connection.begin().await.expect("begin");
    let limit = RowLimit::new(1, 1_048_576).expect("limit");
    let err = tx
        .query_with_limit(
            "INSERT INTO t (id, v) VALUES (2, 'b'), (3, 'c') RETURNING id",
            &Params::none(),
            limit,
        )
        .await
        .expect_err("returning overflow");
    assert_eq!(
        err.database_kind(),
        Some(ProviderErrorKind::Overflow),
        "got {err:?}"
    );
    tx.execute("INSERT INTO t (id, v) VALUES (4, 'ok')", &Params::none())
        .await
        .expect("tx stays usable after caught overflow");
    tx.commit().await.expect("commit");
    drop(connection);

    let rows = db
        .query("SELECT id FROM t ORDER BY id", &Params::none())
        .await
        .expect("query");
    let ids: Vec<i64> = rows
        .iter()
        .map(|r| r.read::<i64>("id").expect("id"))
        .collect();
    assert_eq!(
        ids,
        vec![1, 4],
        "RETURNING-overflow partial writes must be rolled back"
    );
}

// R2-3: dropping a transaction without commit/rollback must roll it back
// before the same connection serves the next ordinary query.
#[tokio::test]
async fn memory_dropped_transaction_rolled_back_before_next_session_query() {
    let db = open_memory().await;
    db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)", &Params::none())
        .await
        .expect("create");
    db.execute("INSERT INTO t (id) VALUES (1)", &Params::none())
        .await
        .expect("seed");

    let mut connection = db.connection().await.expect("connection");
    {
        let mut tx = connection.begin().await.expect("begin");
        tx.execute("INSERT INTO t (id) VALUES (2)", &Params::none())
            .await
            .expect("tx insert");
        drop(tx);
    }
    let row = connection
        .query_one("SELECT COUNT(*) AS n FROM t", &Params::none())
        .await
        .expect("same-connection query after dropped tx")
        .expect("one row");
    assert_eq!(
        row.read::<i64>("n").expect("count"),
        1,
        "dropped tx must be rolled back first"
    );
    connection
        .execute("INSERT INTO t (id) VALUES (3)", &Params::none())
        .await
        .expect("same-connection insert after dropped tx");
    let row = connection
        .query_one("SELECT COUNT(*) AS n FROM t", &Params::none())
        .await
        .expect("count after insert")
        .expect("one row");
    assert_eq!(row.read::<i64>("n").expect("count"), 2);
}
