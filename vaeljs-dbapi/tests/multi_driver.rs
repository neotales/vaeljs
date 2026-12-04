use std::time::Duration;

use vaeljs_dbapi::{DbConfig, Dialect, Driver, ErrorKind, NetworkConfig, Param, Params, compile};

#[cfg(any(
    not(feature = "postgres"),
    not(feature = "mysql"),
    not(feature = "mariadb"),
    not(feature = "mssql"),
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use vaeljs_dbapi::Db;

#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
use vaeljs_dbapi::ProviderErrorKind;

#[test]
fn all_five_drivers_map_to_dialects_and_compile_placeholders() {
    let cases = [
        (Driver::Sqlite, Dialect::Sqlite, "SELECT ?", 1),
        (Driver::Postgres, Dialect::Postgres, "SELECT $1", 1),
        (Driver::MySql, Dialect::MySql, "SELECT ?", 1),
        (Driver::MariaDb, Dialect::MySql, "SELECT ?", 1),
        (Driver::Mssql, Dialect::Mssql, "SELECT @p1", 1),
    ];

    for (driver, expected_dialect, expected_sql, expected_count) in cases {
        let dialect = Dialect::from(driver);
        assert_eq!(dialect, expected_dialect, "{driver:?}");

        let compiled = compile(
            "SELECT @id",
            &Params::named([("id", Param::I64(42))]),
            dialect,
        )
        .expect("compile");
        assert_eq!(compiled.sql(), expected_sql, "{driver:?}");
        assert_eq!(compiled.parameters().len(), expected_count, "{driver:?}");
    }
}

#[test]
fn mariadb_and_network_pool_options_parse_strictly_with_redaction() {
    let cfg = DbConfig::from_json(
        r#"{
            "driver": "mariadb",
            "host": "maria.internal.example",
            "database": "orders_db",
            "user": "maria_svc",
            "password": "ultra_secret_password_123",
            "tls": true,
            "max_connections": 12,
            "connect_timeout_ms": 2500
        }"#,
    )
    .expect("valid mariadb config");

    assert_eq!(cfg.driver(), Driver::MariaDb);
    assert_eq!(Driver::MariaDb.as_str(), "mariadb");
    assert_eq!(Driver::MariaDb.default_port(), Some(3306));

    let net = cfg.network_options().expect("network options");
    assert_eq!(net.port(), 3306);
    assert!(net.tls_enabled());
    assert!(net.has_password());
    assert_eq!(net.max_connections(), 12);
    assert_eq!(net.connect_timeout(), Duration::from_millis(2500));

    let dbg = format!("{cfg:?} {net:?}");
    for secret in [
        "maria.internal.example",
        "orders_db",
        "maria_svc",
        "ultra_secret_password_123",
    ] {
        assert!(!dbg.contains(secret), "Debug leaked `{secret}`: {dbg}");
    }

    // Defaults apply when optional pool/timeout fields are omitted.
    let defaults = DbConfig::mariadb(NetworkConfig::new("h", 3306, "d", "u"));
    let def_net = defaults.network_options().expect("network options");
    assert_eq!(def_net.max_connections(), 5);
    assert_eq!(def_net.connect_timeout(), Duration::from_millis(15_000));
}

#[test]
fn network_config_rejects_invalid_pool_and_timeout_bounds() {
    for bad in [
        r#"{"driver":"postgres","host":"h","database":"d","user":"u","max_connections":0}"#,
        r#"{"driver":"postgres","host":"h","database":"d","user":"u","max_connections":1025}"#,
        r#"{"driver":"mysql","host":"h","database":"d","user":"u","max_connections":"5"}"#,
        r#"{"driver":"mariadb","host":"h","database":"d","user":"u","connect_timeout_ms":0}"#,
        r#"{"driver":"mariadb","host":"h","database":"d","user":"u","connect_timeout_ms":300001}"#,
        r#"{"driver":"mssql","host":"h","database":"d","user":"u","connect_timeout_ms":1.5}"#,
    ] {
        let err = DbConfig::from_json(bad).expect_err(bad);
        assert_eq!(err.kind(), ErrorKind::Config, "{bad}");
    }
}

#[cfg(not(feature = "postgres"))]
#[tokio::test]
async fn postgres_unavailable_when_feature_disabled() {
    assert_driver_unavailable("postgres").await;
}

#[cfg(not(feature = "mysql"))]
#[tokio::test]
async fn mysql_unavailable_when_feature_disabled() {
    assert_driver_unavailable("mysql").await;
}

#[cfg(not(feature = "mariadb"))]
#[tokio::test]
async fn mariadb_unavailable_when_feature_disabled() {
    assert_driver_unavailable("mariadb").await;
}

#[cfg(not(feature = "mssql"))]
#[tokio::test]
async fn mssql_unavailable_when_feature_disabled() {
    assert_driver_unavailable("mssql").await;
}

#[cfg(any(
    not(feature = "postgres"),
    not(feature = "mysql"),
    not(feature = "mariadb"),
    not(feature = "mssql")
))]
async fn assert_driver_unavailable(driver: &str) {
    let json = serde_json::json!({
        "driver": driver,
        "host": "127.0.0.1",
        "port": 1,
        "database": "canary_db_off",
        "user": "canary_user_off",
        "password": "canary_secret_password_off",
        "tls": true,
    })
    .to_string();
    let err = Db::open_json(&json).await.expect_err("feature disabled");
    assert_eq!(err.kind(), ErrorKind::DriverUnavailable, "{driver}");
    let text = format!("{err} {err:?}");
    for secret in [
        "127.0.0.1",
        "canary_db_off",
        "canary_user_off",
        "canary_secret_password_off",
    ] {
        assert!(!text.contains(secret), "error leaked {secret}: {text}");
    }
}

#[cfg(any(
    feature = "postgres",
    feature = "mysql",
    feature = "mariadb",
    feature = "mssql"
))]
async fn assert_loopback_wire_attempt(driver: &str, tls: bool, send_garbage: bool) {
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        if send_garbage && stream.writable().await.is_ok() {
            let _ = stream.try_write(b"NOT_A_VALID_SQL_WIRE_HANDSHAKE\r\n");
        }
        drop(stream);
    });

    let canary_host = "127.0.0.1";
    let canary_db = "canary_db_99";
    let canary_user = "canary_user_88";
    let canary_pass = "canary_secret_pw_77";

    let json = serde_json::json!({
        "driver": driver,
        "host": canary_host,
        "port": port,
        "database": canary_db,
        "user": canary_user,
        "password": canary_pass,
        "tls": tls,
        "max_connections": 2,
        "connect_timeout_ms": 2000,
    })
    .to_string();

    let err = Db::open_json(&json)
        .await
        .expect_err("invalid wire server must fail");
    server.await.expect("server task");

    assert_eq!(
        err.kind(),
        ErrorKind::Database,
        "{driver} (tls={tls}, garbage={send_garbage}) returned {:?}",
        err
    );
    assert!(
        matches!(
            err.database_kind(),
            Some(ProviderErrorKind::Connection | ProviderErrorKind::Timeout)
        ),
        "{driver}: unexpected database_kind {:?}",
        err.database_kind()
    );

    let text = format!("{err} {err:?}");
    let port_str = port.to_string();
    for secret in [canary_host, &port_str, canary_db, canary_user, canary_pass] {
        assert!(
            !text.contains(secret),
            "{driver} error leaked `{secret}`: {text}"
        );
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_attempts_wire_connection_and_redacts_errors() {
    assert_loopback_wire_attempt("postgres", false, false).await;
    assert_loopback_wire_attempt("postgres", false, true).await;
    assert_loopback_wire_attempt("postgres", true, true).await;
}

#[cfg(feature = "mysql")]
#[tokio::test]
async fn mysql_attempts_wire_connection_and_redacts_errors() {
    assert_loopback_wire_attempt("mysql", false, false).await;
    assert_loopback_wire_attempt("mysql", false, true).await;
    assert_loopback_wire_attempt("mysql", true, true).await;
}

#[cfg(feature = "mariadb")]
#[tokio::test]
async fn mariadb_attempts_wire_connection_and_redacts_errors() {
    assert_loopback_wire_attempt("mariadb", false, false).await;
    assert_loopback_wire_attempt("mariadb", false, true).await;
    assert_loopback_wire_attempt("mariadb", true, true).await;

    // Non-loopback plaintext MariaDB is rejected fail-closed with Config.
    let non_loopback = serde_json::json!({
        "driver": "mariadb",
        "host": "db.prod.example.com",
        "port": 3306,
        "database": "app",
        "user": "svc",
        "password": "secret-mariadb-password",
        "tls": false,
    })
    .to_string();
    let err = Db::open_json(&non_loopback)
        .await
        .expect_err("non-loopback plaintext mariadb must fail");
    assert_eq!(err.kind(), ErrorKind::Config);
    let text = format!("{err} {err:?}");
    assert!(!text.contains("db.prod.example.com"), "{text}");
    assert!(!text.contains("secret-mariadb-password"), "{text}");
}

#[cfg(feature = "mssql")]
#[tokio::test]
async fn mssql_attempts_wire_connection_and_redacts_errors() {
    assert_loopback_wire_attempt("mssql", false, false).await;
    assert_loopback_wire_attempt("mssql", false, true).await;
    assert_loopback_wire_attempt("mssql", true, true).await;
}
