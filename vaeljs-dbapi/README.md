# vaeljs-dbapi

Driver-neutral SQL API with strict JSON and DSN configuration, portable named or positional parameters, and deterministic multi-driver schema migrations.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-dbapi
```

The default feature is `sqlite`. Build only the configuration, DSN, binding compiler, and migration-loader layer without any database driver:

```sh
cargo add vaeljs-dbapi --no-default-features
```

Enable opt-in network drivers (`postgres`, `mysql`, `mariadb`, `mssql`, or `all-drivers`):

```sh
cargo add vaeljs-dbapi --features postgres,mysql
```

The API is asynchronous and does not create a runtime. Callers must provide a Tokio runtime (for example `#[tokio::main]` or `#[tokio::test]`).

## What you can do 🔧

**Open a database from strict JSON and run parameterized queries.** `Db::open_json` validates configuration strictly, never echoes config values in errors, and returns rows using [`neotales_dbapi::Row`](https://crates.io/crates/neotales-dbapi).

```rust,no_run
use vaeljs_dbapi::{Db, Param, Params};

async fn run() -> Result<(), vaeljs_dbapi::Error> {
    let db = Db::open_json(r#"{"driver":"sqlite","database":"app.sqlite"}"#).await?;
    db.execute(
        "CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        &Params::none(),
    )
    .await?;

    let insert = Params::named([
        ("id", Param::I64(7)),
        ("name", Param::Text("Ada".to_owned())),
    ]);
    db.execute("INSERT INTO users (id, name) VALUES (@id, @name)", &insert)
        .await?;

    let rows = db
        .query(
            "SELECT name FROM users WHERE id = @id",
            &Params::named([("id", Param::I64(7))]),
        )
        .await?;
    assert_eq!(rows[0].read::<String>("name")?, "Ada");
    db.close().await;
    Ok(())
}
```

**Parse credential-redacting DSNs.** `parse_dsn` accepts `sqlite:`, `postgres://` (`postgresql://`), `mysql://`, `mariadb://`, and `mssql://` (`sqlserver://`), redacting passwords and hosts from `Debug` and error messages.

```rust
use vaeljs_dbapi::{Driver, parse_dsn};

let cfg = parse_dsn("sqlite::memory:")?;
assert_eq!(cfg.driver(), Driver::Sqlite);
# Ok::<(), vaeljs_dbapi::Error>(())
```

**Compile portable `@name` or `?` placeholders across dialects.** `compile` rewrites placeholders with a lexical SQL scanner (`?` for SQLite/MySQL, `$1` for PostgreSQL, `@p1` for SQL Server) without interpolating values or using regexes.

```rust
use vaeljs_dbapi::{Dialect, Param, Params, compile};

let params = Params::named([
    ("id", Param::I64(7)),
    ("name", Param::Text("Ada".to_owned())),
]);
let compiled = compile(
    "SELECT name FROM users WHERE id = @id AND name = @name",
    &params,
    Dialect::Postgres,
)?;
assert_eq!(
    compiled.sql(),
    "SELECT name FROM users WHERE id = $1 AND name = $2"
);
# Ok::<(), vaeljs_dbapi::Error>(())
```

**Run explicit transactions.** Borrow an exclusive `Connection` from the pool, begin a `Transaction`, and commit or roll back explicitly.

```rust,no_run
use vaeljs_dbapi::{Db, Param, Params};

async fn transfer(db: &Db) -> Result<(), vaeljs_dbapi::Error> {
    let mut connection = db.connection().await?;
    let mut transaction = connection.begin().await?;
    transaction
        .execute(
            "INSERT INTO users (id, name) VALUES (@id, @name)",
            &Params::named([
                ("id", Param::I64(8)),
                ("name", Param::Text("Grace".to_owned())),
            ]),
        )
        .await?;
    transaction.commit().await?;
    Ok(())
}
```

**Compile engine-neutral `vael:db` query-builder ASTs (`ast` module).** Both `vaeljs-core` (V8) and `vaeljs-lite-core` (QuickJS, with `vael-db`) decode their JS query objects into [`vaeljs_dbapi::ast::ParsedJsQuery`] and call `compile` so SQL dialect rendering and parameter bounds (`MAX_AST_DEPTH`, `MAX_AST_NODES`, `MAX_AST_PARAMS`) are identical across engines:

```rust
use vaeljs_dbapi::ast::{
    CompiledJsQuery, JsBinOp, JsExpr, JsSelect, JsSelectItem, JsTableRef, ParsedJsAst,
    ParsedJsQuery, compile, provider_dialect_from_str,
};
use vaeljs_dbapi::Value;

let query = ParsedJsQuery {
    ast: ParsedJsAst::Select(JsSelect {
        ctes: Vec::new(),
        distinct: false,
        items: vec![JsSelectItem::Star],
        from: Some(JsTableRef {
            name: "users".to_owned(),
            schema: None,
            alias: None,
        }),
        joins: Vec::new(),
        where_expr: Some(JsExpr::Binary {
            op: JsBinOp::Eq,
            left: Box::new(JsExpr::Col {
                table: None,
                column: "id".to_owned(),
            }),
            right: Box::new(JsExpr::Param(0)),
        }),
        group_by: Vec::new(),
        having: None,
        order_by: Vec::new(),
        limit: None,
        offset: None,
        lock: None,
        set_ops: Vec::new(),
    }),
    params: vec![Value::I64(7)],
};

let dialect = provider_dialect_from_str("sqlite").unwrap();
let compiled = compile(query, dialect)?;
assert!(matches!(compiled, CompiledJsQuery::Select(_)));
# Ok::<(), vaeljs_dbapi::ast::AstError>(())
```

**Inspect, plan, and apply deterministic SQL migrations.** `vaeljs_dbapi::migrate` supports paired `.up.sql`/`.down.sql` and single-file `-- migrate:up` / `-- migrate:down` migrations, read-only `status` and `plan`, `up` / `down`, `verify`, `reconcile`, `flatten`, and `scaffold_migration`.

```rust,no_run
use std::path::Path;
use vaeljs_dbapi::migrate::{
    MigrateOptions, MigrationSource, MigrationTarget, UpOptions, status, up,
};
use vaeljs_dbapi::{Db, parse_dsn};

async fn run_migrations() -> Result<(), Box<dyn std::error::Error>> {
    let db = Db::open(&parse_dsn("sqlite::memory:")?).await?;
    let report = status(
        MigrationTarget::Db(&db),
        MigrationSource::Dir(Path::new("./migrations")),
        &MigrateOptions::default(),
    )
    .await?;
    if !report.pending.is_empty() {
        up(
            MigrationTarget::Db(&db),
            MigrationSource::Dir(Path::new("./migrations")),
            &UpOptions::default(),
        )
        .await?;
    }
    Ok(())
}
```

## Scope

`vaeljs-dbapi` is an engine-neutral Rust database, SQL AST compiler, and migration library built over `neotales-dbapi` and `neotales-migration`. It contains no V8, QuickJS, or `vaeljs-core` dependency and backs `vael:db` and `vael:db/migrate` in both [`vaeljs-core`](../vaeljs-core/README.md) and opt-in [`vaeljs-lite-core`](../vaeljs-lite-core/README.md) (`vael-db`..`vael-db-all` features); see the [Database API architecture note](https://vaeljs.com/architecture/db-api/).

* **Strict configuration (`DbConfig` & `parse_dsn`):** JSON documents require exact lower-case `driver` (`sqlite`, `postgres`, `mysql`, `mariadb`, `mssql`) and reject unknown fields, wrong types, empty strings, and out-of-range numbers. Network drivers default to `tls: true` / `TlsMode::VerifyFull` (fail-closed certificate + hostname verification; opt into cleartext with `tls: false` or `tls_mode: "plaintext"`), default ports `5432`/`3306`/`3306`/`1433`, `max_connections` `1..=1024` (default `5`), and `connect_timeout_ms` `1..=300000` (default `15000`). SQLite accepts `database`, `busy_timeout_ms` (`1..=2147483647`, default `5000`), and `max_connections` (`1..=1024`, default `5`, or `1` for `:memory:`). `password` is wiped on drop and redacted from `Debug`.
* **Portable SQL subset:** Named `@name` and positional `?` placeholders cannot be mixed in one statement; PostgreSQL requires `@name` because bare `?` is its jsonb operator. `?NNN`, `:name`, `$name`, `??`, bare `@`, multi-statement SQL, trigger bodies, MySQL `/*! ... */` / MariaDB `/*M! ... */` executable comments, and ambiguous backslash-escaped strings are rejected rather than guessed.
* **Bounded rows:** `Db::query` enforces `RowLimit::default()` (1,000 rows, 1 MiB); `query_with_limit` takes an explicit bound. Limits fail hard rather than truncating silently.
* **Migration engine (`migrate`):** Enforces `MAX_MIGRATION_FILES` (`1_024`), `MAX_MIGRATION_FILE_BYTES` (`4 MiB`), `MAX_TOTAL_MIGRATION_BYTES` (`32 MiB`), symlink-escape rejection, dialect-specific `{{identifier}}` bindings, and strictly read-only `status()`/`plan()` without creating ledger tables.

## Features

| Feature | Default | What it enables |
| --- | --- | --- |
| `sqlite` | Yes | SQLite pool provider (`neotales-dbapi-sqlite`, `neotales-migration-sqlite`, bundled `rusqlite`). |
| `postgres` | No | PostgreSQL pool and migration provider (`neotales-dbapi-postgres`, `neotales-migration-postgres`, `tokio`). |
| `mysql` | No | MySQL pool and migration provider (`neotales-dbapi-mysql`, `neotales-migration-mysql`, `tokio`). |
| `mariadb` | No | MariaDB pool and migration provider (`neotales-dbapi-mariadb`, `neotales-migration-mariadb`, `tokio`). |
| `mssql` | No | Microsoft SQL Server pool and migration provider (`neotales-dbapi-mssql`, `neotales-migration-mssql`, `tokio`). |
| `all-drivers` | No | Enables `sqlite`, `postgres`, `mysql`, `mariadb`, and `mssql`. |

When a driver's feature is not compiled in, its configuration and DSN still parse and validate strictly, and `Db::open` returns `ErrorKind::DriverUnavailable` without opening a socket.

## Limitations

* **Native-only (not `wasm32`):** Requires native SQLite/C bindings (`rusqlite`) and/or Tokio network SQL drivers; `vaeljs-dbapi` is excluded from `wasm32-unknown-unknown` builds.
* **No implicit runtime:** The crate does not spawn a Tokio runtime; network driver callers (`postgres`, `mysql`, `mariadb`, `mssql`) must run inside one.
* **Dropping futures and uncertain write outcomes:** Dropping an in-flight future cancels without returning a result; effects on the database must be treated as possibly applied. For returned errors, SQLite maps a standalone write with an unknown dispatch outcome to `WriteOutcomeUnknown` and a dispatched `COMMIT` error to `CommitOutcomeUnknown` (`Error::database_kind()`). Do not retry post-dispatch errors automatically: acquire a new connection and verify state.
* **Dropping an uncommitted `Transaction`:** Leaves cleanup to the provider, which discards possibly-active connections instead of returning them to the pool.
* **SQLite `timeoutMs`:** Per-query timeouts via `QueryAst` are rejected by SQLite with `Unsupported`; use `busy_timeout_ms` for lock waits.

## Verification

```sh
cargo test -p vaeljs-dbapi --all-targets
cargo clippy -p vaeljs-dbapi --all-targets -- -D warnings
cargo doc -p vaeljs-dbapi --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
