# vaeljs-dbapi

One SQL API for SQLite, PostgreSQL, MySQL, and Microsoft SQL Server, with strict JSON
configuration and portable named or positional parameters.

By [NeoTales](https://github.com/neotales).

## Status

| Driver | Feature | Configuration | Binding compiler | Provider |
| --- | --- | --- | --- | --- |
| SQLite | `sqlite` (default) | yes | yes | `neotales-dbapi-sqlite` (`neotales-migration-sqlite`) |
| PostgreSQL | `postgres` | yes | yes | `neotales-dbapi-postgres` (`neotales-migration-postgres`) |
| MySQL | `mysql` | yes | yes | `neotales-dbapi-mysql` (`neotales-migration-mysql`) |
| MariaDB | `mariadb` | yes | yes | `neotales-dbapi-mariadb` (`neotales-migration-mariadb`) |
| Microsoft SQL Server | `mssql` | yes | yes | `neotales-dbapi-mssql` (`neotales-migration-mssql`) |

`sqlite` is enabled by default. Network drivers (`postgres`, `mysql`, `mariadb`, `mssql`, or
`all-drivers`) are opt-in Cargo features. When a driver's feature is not enabled in the current
build, its configuration still parses and validates strictly, and `Db::open` returns
`DriverUnavailable` without opening a socket.

`vaeljs-dbapi` stays engine-neutral: the default dependency graph contains no V8, `deno_core`,
or `vaeljs-core` dependency (the `vael:db` and `vael:db/migrate` V8 bindings live in `vaeljs-core`).
See the [Database API architecture note](https://vaeljs.com/architecture/db-api/) for the crate
boundary.

## Install

```sh
cargo add vaeljs-dbapi
```

The default feature is `sqlite`. Build the compiler and configuration layer without a driver:

```sh
cargo add vaeljs-dbapi --no-default-features
```

The API is asynchronous and does not create a runtime. The SQLite provider runs on Tokio, so an
async caller must provide a Tokio runtime (for example `#[tokio::main]` or `#[tokio::test]`).

## Quick start

```rust
use vaeljs_dbapi::{Db, Param, Params};

# async fn run() -> Result<(), vaeljs_dbapi::Error> {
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
# Ok(())
# }
```

## Configuration

The document must be a JSON object with an exact lower-case `driver`. Unknown fields, wrong
types, empty required strings, and out-of-range numbers are errors. Error text never repeats a
configuration value.

SQLite:

```json
{
  "driver": "sqlite",
  "database": "/var/lib/app/app.sqlite",
  "busy_timeout_ms": 5000,
  "max_connections": 5
}
```

| Field | Required | Range |
| --- | --- | --- |
| `database` | yes | non-empty, no NUL |
| `busy_timeout_ms` | no | 1 to 2147483647, default 5000 |
| `max_connections` | no | 1 to 1024, default 5 |

Network drivers (`postgres`, `mysql`, `mariadb`, `mssql`) accept `host`, `port`, `database`,
`user`, optional `password`, optional `tls` / `tls_mode` (default `verify_full` / `tls: true`
enforcing fail-closed certificate and hostname verification; pass `tls: false` or
`tls_mode: "plaintext"` to opt into cleartext), optional `ca_file`, optional `max_connections`
(`1..=1024`, default `5`), and optional `connect_timeout_ms` (`1..=300000`, default `15000`).
Default ports are 5432, 3306, 3306, and 1433. `password` is redacted from `Debug` and has no
public accessor.

## Parameters

Named placeholders are `@name`; positional placeholders are `?`. A statement uses one form or the
other, never both. PostgreSQL requires the named form because a bare `?` is its jsonb operator;
that case is rejected rather than guessed. Names are case-sensitive and limited to ASCII letters,
digits, and underscores, starting with a letter or underscore.

```rust
use vaeljs_dbapi::{Param, Params};

let named = Params::named([("id", Param::I64(7)), ("name", Param::Text("Ada".to_owned()))]);
let positional = Params::positional([Param::I64(7), Param::Text("Ada".to_owned())]);
# let _ = (named, positional);
```

JSON parameters are an array for positional values or an object for named values:

```json
[7, "Ada", null, true, 1.5]
```

```json
{"id": 7, "name": "Ada"}
```

Values are always bound. The compiler emits `?` for SQLite and MySQL, `$1` for PostgreSQL named
parameters, and `@p1` for Microsoft SQL Server. It never interpolates a value into SQL and never
uses a regular expression. SQL text is still code: placeholders protect values, not identifiers or
SQL structure, so do not build the statement itself from untrusted input.

The SQL scanner understands strings, quoted identifiers, comments, PostgreSQL dollar quoting, and
operators that contain `@` or `?`. It rejects ambiguity instead of guessing: `?NNN`, `:name`,
`$name`, `??`, bare `@`, mixed forms, multiple statements, and trigger bodies are errors. MySQL
`--` starts a comment only when the next character is whitespace or a control character, matching
the server rule; `SELECT 1--2` is not a comment. MySQL `/*! ... */` and MariaDB `/*M! ... */`
executable comments are rejected. A string whose closing boundary depends on a
server escape mode (MySQL `NO_BACKSLASH_ESCAPES` or PostgreSQL
`standard_conforming_strings`) is rejected rather than guessed; use an explicit PostgreSQL
`E'...'`/`U&'...'` string or bind the value as a parameter. No configuration flag forces a server
mode. See the crate documentation for the full portable subset.

## Rows and limits

Rows are the published [`neotales_dbapi`](https://crates.io/crates/neotales-dbapi) `Row` type.
`read`/`read_at` convert exactly; `Option<T>` is a matching typed SQL null. `query` is bounded by
`RowLimit::default()` (1,000 rows, 1 MiB); `query_with_limit` takes an explicit bound. A limit is a
hard failure, never a silent truncation.

## Transactions

```rust
use vaeljs_dbapi::{Db, Param, Params};

# async fn run(db: &Db) -> Result<(), vaeljs_dbapi::Error> {
let mut connection = db.connection().await?;
let mut transaction = connection.begin().await?;
transaction
    .execute(
        "INSERT INTO users (id, name) VALUES (@id, @name)",
        &Params::named([("id", Param::I64(8)), ("name", Param::Text("Grace".to_owned()))]),
    )
    .await?;
transaction.commit().await?;
# Ok(())
# }
```

Dropping a transaction without commit or rollback leaves cleanup to the provider, which never
returns a possibly-active connection to the pool.

## Cancellation and uncertain outcomes

The API creates no task and no timeout. Dropping an in-flight future is the cancellation signal:
no result is returned. With SQLite, the provider's progress handler observes a cancellation flag
that the drop sets, and an interrupted dispatched statement discards that connection. The handler
cannot interrupt a blocked user-defined function, a VFS call, or a busy handler; `busy_timeout`
bounds lock waits but is not a prompt-cancellation guarantee. Effects of a dropped future are
unobservable to that call and must be treated as possibly applied, not as proof that nothing
happened. Validation failures detected before dispatch leave the session usable.

A returned error is different. The SQLite provider maps a standalone write with an unknown
dispatch outcome to `WriteOutcomeUnknown`, and a dispatched `COMMIT` error to
`CommitOutcomeUnknown`. That write mapping is narrower than "any error after a write": a fetch can
run `INSERT ... RETURNING`, and `Overflow` (including a row or byte limit), `Decode`, `Constraint`,
or another returned category after dispatch does not prove the write had no effect. Transaction
statements use the provider's general `map_error` and never produce `WriteOutcomeUnknown`, but the
same uncertainty can apply. Do not retry any post-dispatch error automatically: acquire a new
connection and verify the data. Use `Error::database_kind()` to distinguish the categories.

## License

MIT. Direct dependencies are MIT or MIT/Apache-2.0:

- `neotales-dbapi`, `neotales-dbapi-sqlite` — MIT
- `serde_json` — MIT OR Apache-2.0
- `tokio` (dev only) — MIT
- `tempfile` (dev only) — MIT OR Apache-2.0

The SQLite provider’s transitive dependencies are permissive as well: MIT, Apache-2.0,
Unicode-3.0, Unlicense OR MIT, and Zlib. No copyleft license appears in the default graph.
