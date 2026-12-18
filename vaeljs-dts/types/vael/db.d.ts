/**
 * Zero-ORM fluent SQL query builder, safe tagged templates, savepoints, rich
 * SQL types, and strict JSON configuration for `vael:db`.
 *
 * Available in the `vjs` (`vaeljs`) runtime by default and in `vaeljs-lite-core` /
 * `vjs-lite` via the opt-in `vael-db`..`vael-db-all` Cargo features (not
 * available on `wasm32`).
 * Provides async SQLite queries by default, plus optional feature-gated
 * PostgreSQL (`vael-db-postgres`), MySQL (`vael-db-mysql`), MariaDB
 * (`vael-db-mariadb`), and Microsoft SQL Server (`vael-db-mssql`) providers
 * with parameterized execution, bounded row limits, and automatic
 * `COMMIT`/`ROLLBACK`/`SAVEPOINT` handling.
 *
 * @example
 * ```ts
 * import { openSqlite, sql } from "vael:db";
 *
 * await using db = await openSqlite(":memory:");
 * await db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
 * await db.insertInto("users").values({ name: "Ada" }).execute();
 * const users = await db.from("users").select("id", "name").all();
 * const one = await db.sql`SELECT id, name FROM users WHERE name = ${"Ada"}`.first();
 * const byId = await db.sql`SELECT * FROM users WHERE id = ${1}`.first();
 * const frag = sql`SELECT * FROM users WHERE id = ${1}`;
 * console.log(frag.toSql("postgres")); // SELECT * FROM users WHERE id = $1
 * ```
 *
 * Driver-specific connection `options` and vanilla-JS custom providers:
 *
 * @example
 * ```ts
 * import { defineDbProvider, open, registerDbProvider } from "vael:db";
 *
 * const d1 = defineDbProvider<{ accountId: string; databaseId: string; apiToken: string }>({
 *   name: "cloudflare-d1",
 *   dialect: "sqlite",
 *   open: async (config) => ({
 *     query: (sqlText, params) => fetchD1Query(config.options, sqlText, params),
 *     execute: (sqlText, params) => fetchD1Execute(config.options, sqlText, params),
 *   }),
 * });
 * registerDbProvider(d1);
 * await using db = await open({
 *   driver: "cloudflare-d1",
 *   options: { accountId: "acc", databaseId: "db", apiToken: "secret" },
 * });
 * const rows = await db.sql`SELECT * FROM users WHERE id = ${1}`.all();
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:db" {
  /**
   * SQL dialect identifier exposed on `Database.dialect` and `Transaction.dialect`.
   *
   * @since 0.0.0-alpha.2
   */
  export type DbDialect = "sqlite" | "postgres" | "mysql" | "mariadb" | "mssql";

  /**
   * Plain database result row record.
   *
   * Result value types follow the provider's declared column type (DB-10):
   * a `JSON`-declared column's text is parsed into a JS object/array, the
   * same text in a `TEXT` column stays a `string`; `DECIMAL`/`NUMERIC`
   * columns surface as `string`; `BOOLEAN` columns surface as `number`
   * (`1`/`0`, the declared type only types `NULL`s); integers beyond
   * `±(2^53 - 1)` surface as `bigint`; blobs surface as `Uint8Array`;
   * `UUID`/`DATE`/`TIMESTAMP` values surface as ISO `string`s. Tightening a
   * column from `TEXT` to `JSON` therefore changes the JS type of identical
   * payloads — query the declared type you store, or cast in SQL.
   *
   * @since 0.0.0-alpha.2
   */
  export type DbRow = Record<string, unknown>;

  /**
   * Optional schema map (`{ tableName: { colName: colType } }`) for generic
   * autocomplete and row inference on `open<DB>()` / `openSqlite<DB>()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type DbSchema = Record<string, Record<string, unknown>>;

  /**
   * Stable screaming-snake-case error codes reported on `DbError.code`.
   *
   * @since 0.0.0-alpha.0
   */
  export type DbErrorCode =
    | "CONFIG"
    | "DRIVER_UNAVAILABLE"
    | "SQL"
    | "PARAMETER"
    | "CARDINALITY"
    | "DATABASE"
    | "CLOSED"
    | "INVALID_PARAM";

  /**
   * Static constraint classification reported on `DbError.constraintKind`.
   *
   * @since 0.0.0-alpha.2
   */
  export type DbConstraintKind = "Unique" | "ForeignKey" | "NotNull" | "Check";

  /**
   * Redacted database API error with a stable `code`.
   *
   * @since 0.0.0-alpha.0
   */
  export class DbError extends Error {
    /**
     * Error name (`"DbError"`).
     *
     * @since 0.0.0-alpha.0
     */
    override name: "DbError";

    /**
     * Machine-readable database error code.
     *
     * @since 0.0.0-alpha.0
     */
    code: DbErrorCode;

    /**
     * Optional underlying provider error category (for example `"Overflow"`,
     * `"Constraint"`, `"NoRows"`, `"TooManyRows"`, or `"Unsupported"`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly databaseKind?: string;

    /**
     * Optional static invalid-argument reason (for example `"MissingWhereClause"`).
     * Also carries `"RowLimitExceeded"` (result exceeded `maxRows`/`maxBytes`;
     * page with `limit`/`offset`, `stream()`, or raise the limits),
     * `"InsertArityLimit"` (multi-row insert exceeds the single-statement
     * budget; use `values(rows, { chunk })`), `"TransactionPoisoned"`, and
     * `"ReentrantPoolAccess"` (single-connection pool held by a transaction).
     *
     * @since 0.0.0-alpha.2
     */
    readonly reason?: string;

    /**
     * Optional static constraint classification (`"Unique" | "ForeignKey" | "NotNull" | "Check"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly constraintKind?: DbConstraintKind | string;

    /**
     * Construct a `DbError`.
     *
     * @param code Machine-readable `DbErrorCode`.
     * @param message Human-readable redacted error message.
     * @param databaseKind Optional provider error category.
     * @param reason Optional static invalid-argument reason.
     * @param constraintKind Optional static constraint classification.
     * @example
     * ```ts
     * import { DbError } from "vael:db";
     *
     * const err = new DbError("CARDINALITY", "Expected 1 row", "NoRows");
     * console.log(err.code, err.databaseKind);
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(
      code: DbErrorCode,
      message: string,
      databaseKind?: string,
      reason?: string,
      constraintKind?: string,
    );
  }

  /**
   * Strict SQLite database configuration.
   *
   * @since 0.0.0-alpha.0
   */
  export interface SqliteDbConfig {
    /** Driver identifier (`"sqlite"`). @since 0.0.0-alpha.0 */
    driver: "sqlite";
    /** File path or `":memory:"` for an in-memory SQLite database. @since 0.0.0-alpha.0 */
    database: string;
    /** SQLite busy timeout in milliseconds. @since 0.0.0-alpha.0 */
    busy_timeout_ms?: number;
    /** Maximum connection pool size (defaults to `1` for `":memory:"`). @since 0.0.0-alpha.0 */
    max_connections?: number;
    /**
     * Driver-specific SQLite connection options, applied as validated
     * connection pragmas at pool setup. Only the documented keys are
     * accepted; values are matched against fixed allowlists before any
     * SQL is constructed, and option values are never echoed in errors.
     *
     * @example
     * ```ts
     * import { open } from "vael:db";
     *
     * await using db = await open({
     *   driver: "sqlite",
     *   database: "./app.db",
     *   options: { journalMode: "WAL", foreignKeys: true, synchronous: "NORMAL" },
     * });
     * ```
     * @since 0.0.0-alpha.24
     */
    options?: SqliteDbOptions;
  }

  /**
   * Built-in SQLite driver-specific `options` for `open({ driver: "sqlite", options })`.
   *
   * All fields are optional. Unknown keys, wrong types, and out-of-range
   * values reject with `DbError` (`code === "CONFIG"`). The object itself
   * must be a plain non-Proxy object with at most 64 keys and at most
   * 16 KiB of plain data. Option values may be sensitive and are
   * never echoed in error messages or `Debug` output.
   *
   * Session-scoped pragmas (`foreignKeys`, `synchronous`, `cacheSize`,
   * and `journalMode: "MEMORY" | "OFF"`) exist only on the physical
   * connection that applies them. On file-backed databases they
   * therefore need `max_connections: 1` (or `:memory:`) and reject
   * with `CONFIG` on multi-connection pools rather than silently
   * applying to one pooled connection only. Database-persistent
   * journal modes and `busyTimeoutMs` work on any pool size.
   *
   * @since 0.0.0-alpha.24
   */
  export interface SqliteDbOptions {
    /** SQLite journal mode pragma (`"WAL"` is the usual choice for file databases). @since 0.0.0-alpha.24 */
    journalMode?: "WAL" | "DELETE" | "TRUNCATE" | "PERSIST" | "MEMORY" | "OFF";
    /** Enable SQLite foreign-key enforcement (`PRAGMA foreign_keys`). @since 0.0.0-alpha.24 */
    foreignKeys?: boolean;
    /** SQLite synchronous level pragma. @since 0.0.0-alpha.24 */
    synchronous?: "OFF" | "NORMAL" | "FULL" | "EXTRA";
    /** SQLite busy timeout in milliseconds (`1..=2147483647`); equivalent to `busy_timeout_ms`. @since 0.0.0-alpha.24 */
    busyTimeoutMs?: number;
    /** SQLite `cache_size` page count (`-64000..=-1` KiB, or `1..=10000` pages). @since 0.0.0-alpha.24 */
    cacheSize?: number;
  }

  /**
   * Built-in network driver-specific `options` for
   * `open({ driver: "postgres" | "mysql" | "mariadb" | "mssql", options })`.
   *
   * Only genuinely wired keys are accepted, per driver:
   *
   * - every network driver: `connectTimeoutMs`, `trustServerCertificate`;
   * - PostgreSQL only: `applicationName`, `statementTimeoutMs`,
   *   `searchPath`.
   *
   * Any other key — including `charset`, which no built-in network
   * driver configuration exposes — is rejected with a `CONFIG`
   * `DbError` instead of being silently accepted and discarded.
   * (Custom providers registered with `defineDbProvider` still accept
   * arbitrary plain-object `options`.) Option values may hold
   * credentials and are never echoed in errors.
   *
   * @since 0.0.0-alpha.24
   */
  export interface NetworkDbOptions {
    /**
     * Client application name reported to the server
     * (PostgreSQL only; 1..=63 printable ASCII bytes without control
     * characters). @since 0.0.0-alpha.24
     */
    applicationName?: string;
    /** Connect/acquire timeout in milliseconds (`1..=300000`); equivalent to `connect_timeout_ms`. @since 0.0.0-alpha.24 */
    connectTimeoutMs?: number;
    /**
     * Per-statement timeout in milliseconds (PostgreSQL only,
     * `0..=300000`; `0` disables it). @since 0.0.0-alpha.24
     */
    statementTimeoutMs?: number;
    /**
     * Trust the server certificate without chain verification
     * (`true` selects encrypted-but-unverified TLS, `false` selects
     * verified TLS; conflicts with plaintext mode).
     * @since 0.0.0-alpha.24
     */
    trustServerCertificate?: boolean;
    /**
     * Schema search path (PostgreSQL only; comma-separated SQL
     * identifiers, e.g. `"app, public"`). @since 0.0.0-alpha.24
     */
    searchPath?: string;
  }

  /**
   * Network database configuration for feature-gated PostgreSQL, MySQL, MariaDB,
   * and Microsoft SQL Server providers.
   *
   * When the build does not enable the requested driver feature (`vael-db-postgres`,
   * `vael-db-mysql`, `vael-db-mariadb`, `vael-db-mssql`, or `vael-db-all`),
   * `open()` validates the configuration strictly and rejects with
   * `DbError` (`code === "DRIVER_UNAVAILABLE"`).
   *
   * @since 0.0.0-alpha.0
   */
  export interface NetworkDbConfig {
    /** Network SQL driver name. @since 0.0.0-alpha.0 */
    driver: "postgres" | "mysql" | "mariadb" | "mssql";
    /** Database server hostname or IP address. @since 0.0.0-alpha.0 */
    host: string;
    /** Database server TCP port (defaults to `5432`, `3306`, `3306`, or `1433`). @since 0.0.0-alpha.0 */
    port?: number;
    /** Database or catalog name. @since 0.0.0-alpha.0 */
    database: string;
    /** Username for authentication. @since 0.0.0-alpha.0 */
    user: string;
    /** Optional password credential. @since 0.0.0-alpha.0 */
    password?: string;
    /**
     * Whether to enable fail-closed TLS verification for the connection
     * (defaults to `true` / `"verifyFull"`; pass `tls: false` or
     * `tlsMode: "plaintext"` to opt into cleartext).
     *
     * @since 0.0.0-alpha.0
     */
    tls?: boolean;
    /**
     * Explicit transport security mode (`"verifyFull" | "insecure" | "plaintext"`,
     * defaults to `"verifyFull"`).
     *
     * @since 0.0.0-alpha.2
     */
    tlsMode?: "verifyFull" | "insecure" | "plaintext";
    /** Explicit PEM CA certificate bundle path for `"verifyFull"` TLS mode. @since 0.0.0-alpha.2 */
    caFile?: string;
    /** Maximum connection pool size (`1..=1024`, defaults to `5`). @since 0.0.0-alpha.2 */
    max_connections?: number;
    /** Connect/acquire timeout in milliseconds (`1..=300000`, defaults to `15000`). @since 0.0.0-alpha.2 */
    connect_timeout_ms?: number;
    /**
     * Driver-specific network connection options. Only genuinely
     * wired keys are accepted (`connectTimeoutMs` and
     * `trustServerCertificate` on every network driver;
     * `applicationName`, `statementTimeoutMs`, and `searchPath` on
     * PostgreSQL only); any other key is rejected with a `CONFIG`
     * error. The object must be a plain non-Proxy object with at most
     * 64 keys and at most 16 KiB of plain data.
     *
     * @example
     * ```ts
     * import { open } from "vael:db";
     *
     * await using db = await open({
     *   driver: "postgres",
     *   host: "127.0.0.1",
     *   database: "app",
     *   user: "app",
     *   options: { applicationName: "vael-app", statementTimeoutMs: 5000 },
     * });
     * ```
     * @since 0.0.0-alpha.24
     */
    options?: NetworkDbOptions;
  }

  /**
   * Strict JSON configuration accepted by `open(config)`.
   *
   * @since 0.0.0-alpha.0
   */
  export type DbConfig = SqliteDbConfig | NetworkDbConfig;

  /**
   * Opaque options bag forwarded to a custom provider's `transaction()`
   * or `begin()` implementation. Keys are driver-specific; native
   * drivers ignore this object. Providers receive a plain-object clone.
   *
   * @since 0.0.0-alpha.24
   */
  export interface TransactionOptions {
    /** Driver-specific transaction options (provider-defined keys). @since 0.0.0-alpha.24 */
    readonly [key: string]: unknown;
  }

  /**
   * Result optionally returned by a custom provider `execute()`.
   *
   * `Database.execute()` surfaces only `rowsAffected` (matching native
   * `DbExecuteResult`); `lastInsertId` is available to provider-internal
   * callers and migrations that read the raw connection result.
   *
   * @since 0.0.0-alpha.24
   */
  export interface DbProviderExecuteResult {
    /** Number of rows inserted, updated, or deleted. @since 0.0.0-alpha.24 */
    rowsAffected: number;
    /** Last inserted row id, when the provider reports one. @since 0.0.0-alpha.24 */
    lastInsertId?: number | bigint | null;
  }

  /**
   * Transaction connection passed to a custom provider's
   * `transaction(fn)` callback, or returned by its `begin()`.
   *
   * `query`/`execute` receive dialect-compiled SQL and positional
   * parameters exactly like `DbProviderConnection`. Callback-style
   * transaction connections additionally expose
   * `savepoint(name, fn)`; begin-style connections expose
   * `commit()`/`rollback()` and optional one-shot savepoint primitives.
   * When neither `transaction` nor `begin` exists on the pool
   * connection, `Database.transaction()` rejects with
   * `DbError` (`code === "DATABASE"`, `databaseKind === "Unsupported"`).
   *
   * @since 0.0.0-alpha.24
   */
  export interface DbProviderTxConnection {
    /**
     * Run a dialect-compiled query and return rows (or `{ rows }`).
     *
     * @param sql Dialect SQL with positional placeholders for `params`.
     * @param params Ordered bound parameter values.
     * @param opts Per-query bounds (`maxRows`/`maxBytes`/`timeoutMs`).
     * @example
     * ```ts
     * const rows = await tx.query("SELECT * FROM users WHERE id = ?", [1]);
     * ```
     * @since 0.0.0-alpha.24
     */
    query(
      sql: string,
      params: readonly DbParamValue[],
      opts?: DbQueryOptions,
    ): Promise<DbRow[] | { rows: DbRow[] }> | DbRow[] | { rows: DbRow[] };
    /**
     * Run a dialect-compiled write and report affected rows.
     *
     * @param sql Dialect SQL with positional placeholders for `params`.
     * @param params Ordered bound parameter values.
     * @param opts Per-query bounds (`timeoutMs`).
     * @example
     * ```ts
     * const res = await tx.execute("UPDATE users SET active = ? WHERE id = ?", [true, 1]);
     * ```
     * @since 0.0.0-alpha.24
     */
    execute(
      sql: string,
      params: readonly DbParamValue[],
      opts?: DbQueryOptions,
    ): Promise<DbProviderExecuteResult> | DbProviderExecuteResult;
    /**
     * Commit a begin-style transaction.
     * @example
     * ```ts
     * await tx.commit?.();
     * ```
     * @since 0.0.0-alpha.24
     */
    commit?(): Promise<void> | void;
    /**
     * Roll back a begin-style transaction.
     * @example
     * ```ts
     * await tx.rollback?.();
     * ```
     * @since 0.0.0-alpha.24
     */
    rollback?(): Promise<void> | void;
    /**
     * Enter a named savepoint (begin-style one-shot primitive).
     * @example
     * ```ts
     * await tx.savepoint?.("before_seed");
     * ```
     * @since 0.0.0-alpha.24
     */
    savepoint?(name: string): Promise<void> | void;
    /**
     * Release a named savepoint (begin-style one-shot primitive).
     * @example
     * ```ts
     * await tx.releaseSavepoint?.("before_seed");
     * ```
     * @since 0.0.0-alpha.24
     */
    releaseSavepoint?(name: string): Promise<void> | void;
    /**
     * Roll back to a named savepoint (begin-style one-shot primitive).
     * @example
     * ```ts
     * await tx.rollbackToSavepoint?.("before_seed");
     * ```
     * @since 0.0.0-alpha.24
     */
    rollbackToSavepoint?(name: string): Promise<void> | void;
    /**
     * Close the underlying connection, if owned by this handle.
     * @example
     * ```ts
     * await tx.close?.();
     * ```
     * @since 0.0.0-alpha.24
     */
    close?(): Promise<void> | void;
  }

  /**
   * Connection contract for a vanilla-JS custom database provider.
   *
   * Every statement reaching `query`/`execute` has already been compiled
   * for the provider's `dialect` by the shared Rust SQL compiler
   * (`op_vael_db_compile`): fluent builders, `db.sql` fragments,
   * standalone `sql` fragments, and raw portable SQL all arrive as
   * dialect SQL plus ordered positional parameters, with native
   * placeholder numbering (`?`, `$1`, `@p1`), identifier quoting, and
   * injection guards applied. Providers therefore contain zero SQL
   * compiler logic — only transport (HTTP, embedded, WASM, ...).
   *
   * Results are normalized and bounded by `vael:db` itself: rows are
   * cloned into plain objects, `maxRows`/`maxBytes` overflow rejects
   * with `DbError` (`"DATABASE"` / `"Overflow"` / `"RowLimitExceeded"`),
   * and provider errors are sanitized unless they are already
   * `DbError`s. A provider with neither `transaction` nor `begin`
   * rejects `Database.transaction()` cleanly as unsupported.
   *
   * @example
   * ```ts
   * import { defineDbProvider, open } from "vael:db";
   *
   * const turso = defineDbProvider<{ url: string; authToken: string }>({
   *   name: "turso",
   *   dialect: "sqlite",
   *   open: async (config) => ({
   *     // libSQL/Hrana-style HTTP transport: POST { sql, params } to the
   *     // replica endpoint and map the JSON reply back to rows.
   *     query: (sqlText, params) => tursoQuery(config.options, sqlText, params),
   *     execute: (sqlText, params) => tursoExecute(config.options, sqlText, params),
   *     batch: (statements) => tursoBatch(config.options, statements),
   *   }),
   * });
   * await using db = await open({ provider: turso, options: { url: "libsql://x", authToken: "t" } });
   * const rows = await db.sql`SELECT * FROM users WHERE id = ${1}`.all();
   * ```
   * @since 0.0.0-alpha.24
   */
  export interface DbProviderConnection {
    /**
     * Execute a dialect-compiled read and return its rows.
     *
     * @param sql Dialect SQL with positional placeholders for `params`.
     * @param params Ordered bound parameter values.
     * @param opts Effective per-query bounds (`maxRows`, `maxBytes`,
     *   `timeoutMs`, `unusedParams`); providers may honor or ignore them —
     *   `vael:db` enforces row/byte bounds on the returned result either way.
     * @example
     * ```ts
     * const rows = await conn.query("SELECT * FROM users WHERE id = ?", [1], { maxRows: 10 });
     * ```
     * @since 0.0.0-alpha.24
     */
    query(
      sql: string,
      params: readonly DbParamValue[],
      opts?: DbQueryOptions,
    ): Promise<DbRow[] | { rows: DbRow[] }> | DbRow[] | { rows: DbRow[] };
    /**
     * Execute a dialect-compiled write.
     *
     * @param sql Dialect SQL with positional placeholders for `params`.
     * @param params Ordered bound parameter values.
     * @param opts Per-query options (`timeoutMs`).
     * @example
     * ```ts
     * const res = await conn.execute("INSERT INTO users (name) VALUES (?)", ["Ada"]);
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.24
     */
    execute(
      sql: string,
      params: readonly DbParamValue[],
      opts?: DbQueryOptions,
    ): Promise<DbProviderExecuteResult> | DbProviderExecuteResult;
    /**
     * Run `fn` inside a provider transaction (`COMMIT` on resolve,
     * `ROLLBACK` on reject). The callback receives a transaction
     * connection with the same `query`/`execute` contract; it may also
     * expose `savepoint(name, fn)` for nested savepoints.
     * @example
     * ```ts
     * await conn.transaction?.(async (tx) => {
     *   await tx.execute("INSERT INTO users (name) VALUES (?)", ["Ada"]);
     * });
     * ```
     * @since 0.0.0-alpha.24
     */
    transaction?<T>(
      fn: (tx: DbProviderTxConnection) => Promise<T> | T,
      opts?: TransactionOptions,
    ): Promise<T>;
    /**
     * Begin a provider transaction and return its connection
     * (`commit()`/`rollback()` on the returned connection).
     * Alternative to `transaction(fn)`; used when both are absent the
     * handle rejects transactions as unsupported.
     * @example
     * ```ts
     * const tx = await conn.begin?.();
     * await tx?.execute("INSERT INTO users (name) VALUES (?)", ["Ada"]);
     * await tx?.commit?.();
     * ```
     * @since 0.0.0-alpha.24
     */
    begin?(opts?: TransactionOptions): Promise<DbProviderTxConnection> | DbProviderTxConnection;
    /**
     * Execute several compiled statements as one provider batch
     * (for example Cloudflare D1 `db.batch()` or a libSQL pipeline).
     * Optional transport optimization; `vael:db` falls back to
     * sequential `execute()` calls when absent.
     * @example
     * ```ts
     * await conn.batch?.([{ sql: "INSERT INTO users (name) VALUES (?)", params: ["Ada"] }]);
     * ```
     * @since 0.0.0-alpha.24
     */
    batch?(
      statements: ReadonlyArray<{ sql: string; params: readonly DbParamValue[] }>,
    ): Promise<unknown> | unknown;
    /**
     * Close the underlying connection. Optional and idempotent by contract.
     * @example
     * ```ts
     * const conn = await myProvider.open({ driver: "turso", options: {} });
     * await conn.close?.();
     * ```
     * @since 0.0.0-alpha.24
     */
    close?(): Promise<void> | void;
  }

  /**
   * Configuration passed to a custom provider's `open()` and accepted
   * by `vael:db`'s `open()` for custom providers.
   *
   * In user code, identify the provider either by registered name
   * (`{ driver: "cloudflare-d1", options: { ... } }`, after
   * `registerDbProvider`) or inline
   * (`{ provider: myProvider, options: { ... } }`, no registration
   * needed). The object handed to the provider's `open()` is a frozen
   * clone `{ driver, dialect, options }`; `options` is a plain-object
   * deep clone (at most 64 top-level keys), so providers cannot mutate
   * the caller's configuration object.
   *
   * @since 0.0.0-alpha.24
   */
  export interface CustomDbConfig<TOptions = Record<string, unknown>> {
    /**
     * Registered provider name, or (inside the provider's own `open()`)
     * the provider's own name. Built-in driver names (`"sqlite"`,
     * `"postgres"`, `"mysql"`, `"mariadb"`, `"mssql"`) always select the
     * native drivers and can never name a custom provider.
     * @since 0.0.0-alpha.24
     */
    driver: string;
    /** SQL dialect the provider speaks; defaults to the provider's dialect. @since 0.0.0-alpha.24 */
    dialect?: DbDialect;
    /** Inline provider (branded `DbProvider` or plain spec); alternative to a registered `driver` name. @since 0.0.0-alpha.24 */
    provider?: DbProvider<TOptions> | DbProviderSpec<TOptions>;
    /** Provider-specific options (plain object, at most 64 top-level keys). @since 0.0.0-alpha.24 */
    options?: TOptions;
  }

  /**
   * Specification accepted by `defineDbProvider()` / `registerDbProvider()`.
   *
   * @example
   * ```ts
   * import { defineDbProvider } from "vael:db";
   *
   * const d1 = defineDbProvider({
   *   name: "cloudflare-d1",
   *   dialect: "sqlite",
   *   open: async (config) => ({
   *     query: (sqlText, params) => d1Query(config.options, sqlText, params),
   *     execute: (sqlText, params) => d1Execute(config.options, sqlText, params),
   *   }),
   * });
   * ```
   * @since 0.0.0-alpha.24
   */
  export interface DbProviderSpec<TOptions = Record<string, unknown>> {
    /**
     * Lowercase slug (`[a-z][a-z0-9._-]{0,63}`) identifying the provider.
     * Must not collide with a built-in driver name.
     * @since 0.0.0-alpha.24
     */
    name: string;
    /**
     * SQL dialect controlling AST/`sql` placeholder compilation and
     * identifier quoting for every statement this provider receives
     * (defaults to `"sqlite"`).
     * @since 0.0.0-alpha.24
     */
    dialect?: DbDialect;
    /**
     * Open a connection for `config` (a frozen clone whose `options`
     * carry the user-supplied provider options).
     * @example
     * ```ts
     * const spec: DbProviderSpec = {
     *   name: "turso",
     *   open: async (config) => ({
     *     query: (sqlText, params) => tursoQuery(config.options, sqlText, params),
     *     execute: (sqlText, params) => tursoExecute(config.options, sqlText, params),
     *   }),
     * };
     * ```
     * @since 0.0.0-alpha.24
     */
    open(
      config: CustomDbConfig<TOptions>,
    ): DbProviderConnection | Promise<DbProviderConnection>;
  }

  /**
   * Branded, frozen custom provider returned by `defineDbProvider()`
   * and `registerDbProvider()`. Only genuine branded providers (or
   * plain specs, which are branded on registration) are accepted by
   * `open({ provider })` and `vael:db/migrate` custom targets.
   *
   * @since 0.0.0-alpha.24
   */
  export interface DbProvider<TOptions = Record<string, unknown>> {
    /** Provider slug name. @since 0.0.0-alpha.24 */
    readonly name: string;
    /** SQL dialect this provider speaks. @since 0.0.0-alpha.24 */
    readonly dialect: DbDialect;
    /**
     * Open a connection (see `DbProviderSpec.open`).
     * @example
     * ```ts
     * const conn = await provider.open({ driver: "turso", options: { url: "libsql://x" } });
     * const rows = await conn.query("SELECT * FROM users", []);
     * ```
     * @since 0.0.0-alpha.24
     */
    open(
      config: CustomDbConfig<TOptions>,
    ): DbProviderConnection | Promise<DbProviderConnection>;
  }

  /**
   * Typed SQL parameter wrapper created by `sql.uuid`, `sql.date`, `sql.timestamp`,
   * `sql.timestampTz`, `sql.decimal`, or `sql.json`.
   *
   * Wrappers snapshot their (possibly mutable) payload at construction
   * and are cloned again for `SqlFragment.params` previews, so a
   * detached or out-of-bounds resizable-`ArrayBuffer` `Uint8Array`
   * view used as a payload throws `TypeError` instead of silently
   * binding as an empty blob.
   *
   * Typed parameters MUST be created via the `sql.uuid` / `sql.date` /
   * `sql.timestamp` / `sql.timestampTz` / `sql.decimal` / `sql.json`
   * (`param.*`) helpers above: only genuine branded wrappers are
   * recognized (in O(1)), and plain structural objects that merely
   * copy this shape (`{ __vaelDbKind: "typed_param", type, value }`)
   * are rejected with `DbError("INVALID_PARAM")` immediately at
   * snapshot/fragment construction.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbTypedParam<V = unknown> {
    readonly __vaelDbKind: "typed_param";
    readonly type: "uuid" | "date" | "timestamp" | "timestampTz" | "decimal" | "json";
    readonly value: unknown;
    readonly __type?: V;
  }

  /**
   * Single scalar, binary, or typed SQL parameter value.
   *
   * Parameter values are snapshotted (detached clones for
   * `Uint8Array`/`Date`/typed-parameter wrappers) when they are bound
   * into a fragment or a statement call, so later mutation of the
   * caller's value cannot change the bound input. A detached or
   * out-of-bounds resizable-`ArrayBuffer` `Uint8Array` view throws
   * `TypeError` at bind time (a synchronous throw for fragment
   * construction, a rejection from async transaction terminals)
   * rather than binding as an empty blob. Fragment-construction
   * bounds are documented on `SqlFragment`.
   *
   * @since 0.0.0-alpha.0
   */
  export type DbParamValue =
    | null
    | boolean
    | number
    | bigint
    | string
    | Uint8Array
    | DbTypedParam;

  /**
   * Positional (`?`) or named (`@name`) parameters for a SQL statement.
   *
   * @since 0.0.0-alpha.0
   */
  export type DbParams =
    | undefined
    | null
    | readonly DbParamValue[]
    | Record<string, DbParamValue>;

  /**
   * Per-query execution bounds (`maxRows` <= 100,000, `maxBytes` <= 32 MiB, `timeoutMs` <= 300,000).
   *
   * Reads are bounded, never silently truncated: exceeding `maxRows` or
   * `maxBytes` throws `DbError` with `databaseKind: "Overflow"` and
   * `reason: "RowLimitExceeded"`. Page large results with
   * `limit()`/`offset()` (add `orderBy()` for stable pages), raise
   * `maxRows`/`maxBytes`, check `count()` first, or use `stream()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbQueryOptions {
    /** Per-query deadline in milliseconds (`1..=300000`). Note: SQLite rejects `timeoutMs` with `Unsupported`. @since 0.0.0-alpha.2 */
    readonly timeoutMs?: number;
    /** Maximum result rows (`1..=100000`, defaults to `1000`). @since 0.0.0-alpha.2 */
    readonly maxRows?: number;
    /** Maximum aggregate result bytes (`1..=33554432`, defaults to `1048576`). @since 0.0.0-alpha.2 */
    readonly maxBytes?: number;
    /**
     * Whether supplied parameters the statement does not reference are an
     * error (`"error"`, the default) or ignored (`"ignore"`). Missing
     * parameters are always an error. Applies to raw string/parameter
     * calls (`query`/`execute`/`queryOne`); builder AST parameters are
     * generated from the query itself. @since 0.0.0-alpha.23
     */
    readonly unusedParams?: "error" | "ignore";
  }

  /**
   * Options for `stream()` iterators.
   *
   * @since 0.0.0-alpha.23
   */
  export interface DbStreamOptions {
    /** Rows per paged query (`1..=100000`, defaults to `500`). @since 0.0.0-alpha.23 */
    readonly batch?: number;
  }

  /**
   * Result returned by `execute()`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface DbExecuteResult {
    /**
     * Number of rows inserted, updated, or deleted by the statement.
     *
     * @since 0.0.0-alpha.0
     */
    rowsAffected: number;
  }

  /**
   * Qualified or aliased SQL table reference.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbTableRef<Name extends string = string, Alias extends string = Name> {
    /** Table name. @since 0.0.0-alpha.2 */
    readonly name: Name;
    /** Optional schema qualifier. @since 0.0.0-alpha.2 */
    readonly schema?: string;
    /** Optional table alias. @since 0.0.0-alpha.2 */
    readonly as?: Alias;
  }

  /**
   * Explicit SQL column or identifier reference (`col(...)` / `sql.ident(...)`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbColumnRef<T extends string = string, C extends string = string> {
    readonly __vaelDbKind?: "column";
    readonly table?: T;
    readonly column: C;
  }

  /**
   * Composable AST expression node built by `ExprBuilder` or `func()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbExpr<V = unknown> {
    readonly __vaelDbKind?: "expr";
    readonly __type?: V;
  }

  /**
   * Parameterized SQL fragment returned by the `sql` tagged template or `sql.raw` / `sql.join`.
   *
   * Fragment bounds are enforced at construction time (including for
   * fragments composed from other fragments -- counts are
   * occurrence-inclusive across the whole expanded fragment DAG, so
   * composing a shared sub-fragment many times cannot amplify them):
   * at most `4,096` parameters (`MAX_SQL_PARAMS`), at most `16,384`
   * expanded parts (`MAX_FRAGMENT_PARTS`), and at most `16 MiB`
   * (`16,777,216` bytes) of total expanded binary parameter bytes
   * (`MAX_FRAGMENT_BLOB_BYTES`). Exceeding any bound throws `DbError`
   * with `code: "INVALID_PARAM"` immediately, before the fragment is
   * frozen or any parameter array is copied for execution.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SqlFragment {
    readonly __vaelDbKind?: "sql_fragment";
    /**
     * Preview SQL string with `?` placeholders and double-quoted identifiers.
     *
     * This is a preview only; execution re-renders the fragment for the
     * bound handle's dialect. The expanded-fragment bounds documented on
     * `SqlFragment` apply to the fragment this preview was built from.
     *
     * @since 0.0.0-alpha.2
     */
    readonly sql: string;
    /**
     * Ordered parameter values bound by this fragment.
     *
     * Every read returns a fresh frozen array of detached parameter
     * snapshots: mutable values (`Uint8Array`, `Date`, and
     * typed-parameter wrappers such as `sql.date(...)`) are cloned, so
     * mutating a preview value (for example `frag.params[0][0] = 0xff`)
     * after submitting `tx.execute(frag)` cannot mutate the values the
     * runner actually binds, and repeated reads never observe each
     * other's mutations.
     *
     * @since 0.0.0-alpha.2
     */
    readonly params: readonly DbParamValue[];
    /**
     * Render this fragment into dialect-specific SQL and parameters.
     *
     * @param dialect Target SQL dialect.
     * @throws {DbError} (`"INVALID_PARAM"` or `"SQL"`) on invalid SQL or placeholder syntax.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT * FROM users WHERE id = ${42}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    toSql(dialect: DbDialect): RenderedSql;
  }

  /**
   * Dialect-specific rendered SQL text paired with its ordered bound parameters.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RenderedSql {
    /** Dialect-specific rendered SQL text. @since 0.0.0-alpha.2 */
    readonly sql: string;
    /** Ordered bound parameter values. @since 0.0.0-alpha.2 */
    readonly params: unknown[];
  }

  /**
   * Supported binary comparison operators for fluent `where()` / `orWhere()` calls.
   *
   * @since 0.0.0-alpha.2
   */
  export type CompareOp =
    | "="
    | "=="
    | "eq"
    | "!="
    | "<>"
    | "ne"
    | "<"
    | "lt"
    | "<="
    | "le"
    | "lte"
    | ">"
    | "gt"
    | ">="
    | "ge"
    | "gte"
    | "like"
    | "notLike"
    | "ilike"
    | "iLike"
    | "notIlike"
    | "notILike";

  /**
   * Covariant read-only query shape satisfied by any `SelectBuilder`,
   * regardless of schema `<DB>`, table `<T>`, or source `TableRow`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AnySelectBuilder<out SelectedRow = DbRow> {
    /**
     * Render this query for `dialect` (or the bound handle's dialect).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`) when the query AST is incomplete, dialect is invalid, or compilation fails.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").select("id", "name").where("active", true);
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    toSql(dialect?: DbDialect): RenderedSql;
    /**
     * Execute and return all matching rows (bounded by `DbQueryOptions`).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.from("users").select("id", "name").all();
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    all(): Promise<SelectedRow[]>;
    /**
     * Stream rows in bounded batches (`{ batch }`, default `500`) via
     * paged re-execution (`LIMIT`/`OFFSET` per batch), honoring any
     * `limit()`/`offset()` already set on the builder. Add `orderBy()` for
     * stable paging. Each batch is independently bounded by
     * `DbQueryOptions`, so results larger than `maxRows` stream instead of
     * failing with `RowLimitExceeded`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid stream options.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * for await (const row of db.from("users").orderBy("id").stream({ batch: 100 })) {
     *   console.log(row);
     * }
     * ```
     * @since 0.0.0-alpha.23
     */
    stream(opts?: DbStreamOptions): AsyncGenerator<SelectedRow>;
    /**
     * Execute with `LIMIT 1` and return the first row, or `null`.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.from("users").where("email", "ada@example.com").first();
     * console.log(user);
     * ```
     * @since 0.0.0-alpha.2
     */
    first(): Promise<SelectedRow | null>;
    /**
     * Execute with `LIMIT 2` and return the single matching row.
     *
     * @throws {DbError} (`"CARDINALITY"` / `NoRows` or `TooManyRows`) unless exactly 1 row matches.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.from("users").where("id", 1).one();
     * console.log(user);
     * ```
     * @since 0.0.0-alpha.2
     */
    one(): Promise<SelectedRow>;
    /**
     * Execute an `EXISTS (...)` check and return whether at least one row matches.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const hasAdmin = await db.from("users").where("role", "admin").exists();
     * console.log(hasAdmin);
     * ```
     * @since 0.0.0-alpha.2
     */
    exists(): Promise<boolean>;
    /**
     * Execute `SELECT COUNT(*)` and return the row count.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) if combined with explicit projection/`distinct`/CTEs/`groupBy`/`having`/`orderBy`/`limit`/`offset`/lock, or on query failure.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const total = await db.from("users").where("active", true).count();
     * console.log(total);
     * ```
     * @since 0.0.0-alpha.2
     */
    count(): Promise<number | bigint>;
  }

  /**
   * Covariant mutation query shape satisfied by any `InsertBuilder`,
   * `UpdateBuilder`, or `DeleteBuilder`, regardless of `<DB>`, `<T>`, or `<Row>`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AnyMutationBuilder<out ReturningRow = never> {
    readonly __vaelReturning?: ReturningRow;
    /**
     * Render this mutation query for `dialect` (or the bound handle's dialect).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`) when the query AST is incomplete, dialect is invalid, or compilation fails.
     * @example
     * ```ts
     * import { insertInto } from "vael:db";
     *
     * const q = insertInto("users").values({ name: "Ada" });
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    toSql(dialect?: DbDialect): RenderedSql;
    /**
     * Execute the mutation without `RETURNING` rows and return `{ rowsAffected }`.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const res = await db.update("users").set("active", false).where("id", 5).execute();
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.2
     */
    execute(): Promise<DbExecuteResult>;
    /**
     * Execute with `RETURNING` and return all affected rows.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.insertInto("users").values([{ name: "Ada" }, { name: "Grace" }]).returningAll().all();
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    all(): Promise<ReturningRow[]>;
    /**
     * Execute with `RETURNING` and return the first row, or `null`.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const row = await db.update("users").set("name", "Ada Lovelace").where("id", 1).returningAll().first();
     * console.log(row);
     * ```
     * @since 0.0.0-alpha.2
     */
    first(): Promise<ReturningRow | null>;
    /**
     * Execute with `RETURNING` and expect exactly one affected row.
     *
     * @throws {DbError} (`"CARDINALITY"` / `NoRows` or `TooManyRows`) unless exactly 1 row is returned.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const created = await db.insertInto("users").values({ name: "Ada" }).returning("id").one();
     * console.log(created.id);
     * ```
     * @since 0.0.0-alpha.2
     */
    one(): Promise<ReturningRow>;
  }

  /**
   * Expression builder passed to `.where((eb) => ...)`, `.orWhere(...)`,
   * `.having(...)`, and `.join(table, (eb) => ...)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ExprBuilder<Row = DbRow> {
    /**
     * Reference an unqualified column in `Row`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.gt(eb.col("age"), 18));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").join("orders", (eb) =>
     *   eb.eq(eb.col("users", "id"), eb.col("orders", "user_id")),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    col<K extends keyof Row & string>(column: K): DbExpr<Row[K]>;
    /** Reference a table-qualified column (`table.column`). @since 0.0.0-alpha.2 */
    col(table: string, column: string): DbExpr<unknown>;
    /**
     * Bind a literal scalar, binary, or typed parameter value.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.gt(eb.lit(100), eb.col("score")));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    lit<V extends DbParamValue>(value: V): DbExpr<V>;
    /**
     * Alias for `lit(value)`: bind a parameter value.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.eq("role", eb.val("admin")));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    val<V extends DbParamValue>(value: V): DbExpr<V>;
    /**
     * Emit a SQL `NULL` literal expression.
     *
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("name", "anon").where((eb) => eb.ne("name", eb.null()));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    null(): DbExpr<null>;
    /**
     * Reference `EXCLUDED.<column>` (or `VALUES(<column>)` on MySQL/MariaDB) in conflict updates.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("counters").where((eb) => eb.gt(eb.excluded("total"), 0));
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    excluded(column: string): DbExpr<unknown>;
    /**
     * Build `lhs = rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.eq("status", "active"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.eq(eb.col("users", "id"), eb.lit(7)));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    eq<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs = rhs`. @since 0.0.0-alpha.2 */
    eq(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Build `lhs <> rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.ne("role", "guest"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.ne(eb.col("users", "status"), "deleted"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    ne<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs <> rhs`. @since 0.0.0-alpha.2 */
    ne(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Build `lhs < rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.lt("total", 100));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.lt(eb.col("paid"), eb.col("total")));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    lt<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs < rhs`. @since 0.0.0-alpha.2 */
    lt(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Build `lhs <= rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.lte("retries", 3));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.lte(eb.col("discount"), eb.col("subtotal")));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    lte<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs <= rhs`. @since 0.0.0-alpha.2 */
    lte(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Alias for `lte(lhs, rhs)`: build `lhs <= rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.le("retries", 3));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    le(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Build `lhs > rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.gt("age", 21));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.gt(eb.func("LENGTH", eb.col("name")), 3));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    gt<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs > rhs`. @since 0.0.0-alpha.2 */
    gt(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Build `lhs >= rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.gte("score", 10));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").having((eb) => eb.gte(eb.countAll(), 5));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    gte<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs >= rhs`. @since 0.0.0-alpha.2 */
    gte(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Alias for `gte(lhs, rhs)`: build `lhs >= rhs`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.ge("score", 10));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    ge(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    /**
     * Build `lhs LIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.like("email", "%@example.com"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.like(eb.col("users", "name"), "Ada%"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    like<K extends keyof Row & string>(column: K, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /** Build `lhs LIKE pattern`. @since 0.0.0-alpha.2 */
    like(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /**
     * Build `lhs NOT LIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.notLike("email", "%@spam.test"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    notLike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /**
     * Build dialect-portable case-insensitive `ILIKE` (`ILIKE` on PostgreSQL, `LOWER(...) LIKE LOWER(...)` elsewhere).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.iLike("name", "%ada%"));
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.iLike(eb.col("users", "email"), "%@EXAMPLE.COM"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    iLike<K extends keyof Row & string>(column: K, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /** Build dialect-portable case-insensitive `ILIKE`. @since 0.0.0-alpha.2 */
    iLike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /**
     * Alias for `iLike`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.ilike("name", "ada%"));
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    ilike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /**
     * Build negated case-insensitive `NOT (lhs ILIKE pattern)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.notILike("email", "%@blocked.org"));
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    notILike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /**
     * Alias for `notILike`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.notIlike("email", "%@blocked.org"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    notIlike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    /**
     * Build `column IN (...)` from a value list or scalar subquery.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.inList("role", ["admin", "editor"]));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const activeIds = select("memberships").select("user_id").where("active", true);
     * const q = select("users").where((eb) => eb.inList(eb.col("users", "id"), activeIds));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    inList<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): DbExpr<boolean>;
    /** Build `lhs IN (...)` from a value list or scalar subquery. @since 0.0.0-alpha.2 */
    inList(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): DbExpr<boolean>;
    /**
     * Alias for `inList`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.in("status", ["open", "pending"]));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    in(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): DbExpr<boolean>;
    /**
     * Build `column NOT IN (...)` from a value list or scalar subquery.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.notInList("status", ["banned", "deleted"]));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const blocked = select("blocked_users").select("user_id");
     * const q = select("users").where((eb) => eb.notInList(eb.col("id"), blocked));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    notInList<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): DbExpr<boolean>;
    /** Build `lhs NOT IN (...)` from a value list or scalar subquery. @since 0.0.0-alpha.2 */
    notInList(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): DbExpr<boolean>;
    /**
     * Alias for `notInList`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.notIn("role", ["guest"]));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    notIn(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): DbExpr<boolean>;
    /**
     * Build `column IS NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.isNull("deleted_at"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    isNull(column: (keyof Row & string) | DbExpr<unknown> | DbColumnRef): DbExpr<boolean>;
    /**
     * Build `column IS NOT NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.isNotNull("verified_at"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    isNotNull(column: (keyof Row & string) | DbExpr<unknown> | DbColumnRef): DbExpr<boolean>;
    /**
     * Build `column BETWEEN low AND high`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.between("total", 10, 100));
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").where((eb) => eb.between(eb.col("orders", "age"), 18, 65));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    between<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbExpr<Row[K]> | DbTypedParam,
      high: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): DbExpr<boolean>;
    /** Build `lhs BETWEEN low AND high`. @since 0.0.0-alpha.2 */
    between(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): DbExpr<boolean>;
    /**
     * Build `lhs NOT BETWEEN low AND high`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("events").where((eb) => eb.notBetween("priority", 1, 3));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    notBetween(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): DbExpr<boolean>;
    /**
     * Combine predicates with logical `AND`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) =>
     *   eb.and(eb.eq("active", true), eb.gte("age", 18)),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    and(...predicates: readonly (DbExpr<boolean> | SqlFragment)[]): DbExpr<boolean>;
    /**
     * Combine predicates with logical `OR`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) =>
     *   eb.or(eb.eq("role", "admin"), eb.eq("role", "owner")),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    or(...predicates: readonly (DbExpr<boolean> | SqlFragment)[]): DbExpr<boolean>;
    /**
     * Negate a predicate with `NOT (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.not(eb.eq("archived", true)));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    not(predicate: DbExpr<boolean> | SqlFragment): DbExpr<boolean>;
    /**
     * Build arithmetic addition `(lhs + rhs)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("items").where((eb) => eb.gt(eb.add(eb.col("price"), eb.col("tax")), 100));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    add(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    /**
     * Build arithmetic subtraction `(lhs - rhs)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("accounts").where((eb) => eb.gte(eb.sub(eb.col("balance"), eb.col("hold")), 0));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    sub(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    /**
     * Build arithmetic multiplication `(lhs * rhs)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("line_items").where((eb) => eb.gt(eb.mul(eb.col("qty"), eb.col("price")), 50));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    mul(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    /**
     * Build arithmetic division `(lhs / rhs)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("stats").where((eb) => eb.gt(eb.div(eb.col("hits"), eb.col("visits")), 0.5));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    div(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    /**
     * Build arithmetic negation `(-expr)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("ledger").where((eb) => eb.lt(eb.neg(eb.col("delta")), 0));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    neg(expr: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    /**
     * Build a validated SQL function call `name(...args)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.eq(eb.func("LOWER", eb.col("email")), "ada@example.com"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    func<V = unknown>(name: string, ...args: readonly unknown[]): DbExpr<V>;
    /**
     * Build `COUNT(*)`.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").groupBy("user_id").having((eb) => eb.gt(eb.countAll(), 3));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    countAll(): DbExpr<number | bigint>;
    /**
     * Build `COUNT(*)` or `COUNT(expr)`.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) if combined with explicit projection/`distinct`/CTEs/`groupBy`/`having`/`orderBy`/`limit`/`offset`/lock, or on query failure.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").groupBy("user_id").having((eb) => eb.gte(eb.count(eb.col("id")), 1));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    count(expr?: unknown): DbExpr<number | bigint>;
    /**
     * Build `SUM(expr)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").groupBy("user_id").having((eb) => eb.gt(eb.sum(eb.col("total")), 1000));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    sum(expr: unknown): DbExpr<number | bigint | string | null>;
    /**
     * Build `AVG(expr)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("reviews").groupBy("product_id").having((eb) => eb.gte(eb.avg(eb.col("rating")), 4));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    avg(expr: unknown): DbExpr<number | null>;
    /**
     * Build `MIN(expr)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("prices").groupBy("sku").having((eb) => eb.lt(eb.min(eb.col("cents")), 500));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    min<V = unknown>(expr: unknown): DbExpr<V | null>;
    /**
     * Build `MAX(expr)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("prices").groupBy("sku").having((eb) => eb.gt(eb.max(eb.col("cents")), 5000));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    max<V = unknown>(expr: unknown): DbExpr<V | null>;
    /**
     * Build `COALESCE(...args)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) => eb.eq(eb.coalesce(eb.col("nickname"), eb.col("name")), "Ada"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    coalesce<V = unknown>(...args: readonly unknown[]): DbExpr<V>;
    /**
     * Build a searched `CASE WHEN ... THEN ... [ELSE ...] END` expression.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where((eb) =>
     *   eb.eq(
     *     eb.caseWhen([[eb.gte("score", 90), "A"]], "B"),
     *     "A",
     *   ),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    caseWhen<V = unknown>(
      arms: readonly (readonly [DbExpr<boolean> | SqlFragment, unknown] | { readonly when: DbExpr<boolean> | SqlFragment; readonly then: unknown })[],
      elseExpr?: unknown,
    ): DbExpr<V>;
    /**
     * Build an `EXISTS (SELECT ...)` predicate.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const sub = select("orders").select("id").where("status", "paid");
     * const q = select("users").where((eb) => eb.exists(sub));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    exists(subquery: AnySelectBuilder<unknown>): DbExpr<boolean>;
    /**
     * Embed a scalar `SelectBuilder` as a parenthesized subquery expression.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { func, select } from "vael:db";
     *
     * const maxScore = select("scores").select({ m: func("MAX", "points") });
     * const q = select("scores").where((eb) => eb.eq("points", eb.subquery(maxScore)));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    subquery<V = unknown>(subquery: AnySelectBuilder<unknown>): DbExpr<V>;
    /**
     * Embed a validated raw SQL expression fragment (`sql.raw` semantics).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("events").where((eb) => eb.eq(eb.raw("strftime('%Y', created_at)"), "2026"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    raw(fragment: SqlFragment | string, params?: readonly DbParamValue[]): DbExpr<unknown>;
    /**
     * Select a dialect-specific expression with an optional default fallback.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select, sql } from "vael:db";
     *
     * const q = select("users").where((eb) =>
     *   eb.eq("created_day", eb.byDialect(sql.raw("CURRENT_DATE"), { postgres: sql.raw("CURRENT_DATE") })),
     * );
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    byDialect<V = unknown>(
      defaultExpr: unknown,
      overrides: Partial<Record<DbDialect, unknown>>,
    ): DbExpr<V>;
  }

  type TableNameOf<T> = T extends DbTableRef<infer N, string>
    ? N
    : T extends string
      ? T
      : never;

  type DbRowFor<DB, K> = K extends keyof DB
    ? DB[K] extends object
      ? DB[K]
      : DbRow
    : DbRow;

  type ResolveTableRow<DB, T> = DbRowFor<DB, TableNameOf<T>>;

  type IsInitialUnselected<TableRow, Current> =
    string extends keyof TableRow
      ? string extends keyof Current
        ? true
        : false
      : [TableRow] extends [Current]
        ? [Current] extends [TableRow]
          ? true
          : false
        : false;

  type MergeSelected<TableRow, Current, Next> =
    IsInitialUnselected<TableRow, Current> extends true ? Next : Current & Next;

  type JoinSelectedRow<TableRow, SelectedRow> =
    IsInitialUnselected<TableRow, SelectedRow> extends true ? DbRow : SelectedRow;

  /**
   * Immutable fluent `SELECT` query builder.
   *
   * `TableRow` tracks the source table's columns for `.where()`, `.groupBy()`,
   * `.orderBy()`, and chained `.select()`, while `SelectedRow` tracks the
   * projected result row shape returned by `.all()`, `.first()`, `.one()`,
   * `.value()`, and `.pluck()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SelectBuilder<
    DB = DbSchema,
    T extends string = string,
    TableRow = DbRowFor<DB, T>,
    SelectedRow = TableRow,
  > extends AnySelectBuilder<SelectedRow> {
    /**
     * Set or replace the `FROM` table or CTE name.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const recent = select("events").select("id", "kind").limit(10);
     * const q = select().with("recent", recent).from("recent").select("kind");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    from<NextT extends (keyof DB & string) | (string & {}) | DbTableRef>(
      table: NextT,
    ): SelectBuilder<DB, TableNameOf<NextT>, ResolveTableRow<DB, NextT>, ResolveTableRow<DB, NextT>>;
    /**
     * Attach a non-recursive Common Table Expression (`WITH name AS (...)`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const activeUsers = select("users").select("id", "name").where("active", true);
     * const q = select().with("active_users", activeUsers).from("active_users").select("id", "name");
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    with(name: string, cte: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Attach a recursive Common Table Expression (`WITH RECURSIVE name AS (...)`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select, sql } from "vael:db";
     *
     * const tree = select("categories").whereNull("parent_id").unionAll(
     *   select("categories").join("tree", "categories.parent_id", "tree.id"),
     * );
     * const q = select().withRecursive("tree", tree).from("tree").select("id", "name");
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    withRecursive(name: string, cte: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Emit `SELECT DISTINCT`.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").select("country").distinct();
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    distinct(): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Project one or more columns from `TableRow`. Chained `.select()` calls append items.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").select("id", "email");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").select(["id", "name"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { func, select } from "vael:db";
     *
     * const q = select("orders").select({
     *   userId: "user_id",
     *   orderCount: func("COUNT", "*"),
     * }).groupBy("user_id");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select, sql } from "vael:db";
     *
     * const q = select("users").select(col("users", "id"), sql`LOWER(email) AS email_lc`);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    select<K extends keyof TableRow & string>(
      first: K,
      ...rest: readonly K[]
    ): SelectBuilder<DB, T, TableRow, MergeSelected<TableRow, SelectedRow, Pick<TableRow, K>>>;
    /** Project a non-empty array of column names from `TableRow`. @since 0.0.0-alpha.2 */
    select<K extends keyof TableRow & string>(
      columns: readonly [K, ...K[]],
    ): SelectBuilder<DB, T, TableRow, MergeSelected<TableRow, SelectedRow, Pick<TableRow, K>>>;
    /** Project an alias map `{ alias: columnOrExpr }`. @since 0.0.0-alpha.2 */
    select<M extends Record<string, (keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment>>(
      projection: M,
    ): SelectBuilder<
      DB,
      T,
      TableRow,
      MergeSelected<
        TableRow,
        SelectedRow,
        { [P in keyof M]: M[P] extends keyof TableRow ? TableRow[M[P]] : M[P] extends DbExpr<infer V> ? V : unknown }
      >
    >;
    /** Project one or more columns, expressions, `DbColumnRef`s, or `SqlFragment`s. @since 0.0.0-alpha.2 */
    select(
      first: (keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment,
      ...rest: readonly ((keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment)[]
    ): SelectBuilder<DB, T, TableRow, DbRow>;
    /**
     * Append `*` to the projection list.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").selectAll().where("active", true);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    selectAll(): SelectBuilder<DB, T, TableRow, TableRow>;
    /**
     * Append `table.*` to the projection list.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").join("profiles", "users.id", "profiles.user_id").selectTableAll("users");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    selectTableAll(table: string): SelectBuilder<DB, T, TableRow, DbRow>;
    /**
     * Add an `AND` equality condition (`column = value`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where("role", "admin").where("age", ">=", 18);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where({ role: "member", active: true });
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const q = select("users")
     *   .where((eb) => eb.or(eb.eq("role", "admin"), eb.eq("role", "owner")))
     *   .where(col("users", "deleted_at"), "=", null);
     * console.log(q.toSql("sqlite"));
     * ```
     *
     * Grouping (DB-18): `where`/`orWhere` conditions combine strictly
     * left-to-right — a mode change closes the previous group. So
     * `.where(a).orWhere(b).where(c)` renders `((a OR b) AND c)`, NOT the
     * SQL-precedence reading `a OR (b AND c)`; and `.where(a).where(b)
     * .orWhere(c)` renders `((a AND b) OR c)`. Use `whereGroup()` /
     * `orWhereGroup()` (or `eb.and`/`eb.or` inside a callback) for explicit
     * parentheses. A literal `null` value with `=`/`!=` compiles to
     * `IS NULL` / `IS NOT NULL` (never `= NULL`).
     *
     * @since 0.0.0-alpha.2
     */
    where<K extends keyof TableRow & string>(
      column: K,
      value: TableRow[K] | DbExpr<TableRow[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `AND` comparison condition (`column op value`). @since 0.0.0-alpha.2 */
    where<K extends keyof TableRow & string>(
      column: K,
      op: CompareOp,
      value: TableRow[K] | DbExpr<TableRow[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `AND` equality conditions for all non-`undefined` keys in `criteria`. @since 0.0.0-alpha.2 */
    where(criteria: Partial<{ [K in keyof TableRow]: TableRow[K] | undefined }>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `AND` predicate built via `ExprBuilder`. @since 0.0.0-alpha.2 */
    where(fn: (eb: ExprBuilder<TableRow>) => DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `AND` predicate expression or `SqlFragment`. @since 0.0.0-alpha.2 */
    where(predicate: DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `AND` comparison on a `DbColumnRef` or `DbExpr`. @since 0.0.0-alpha.2 */
    where(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add an `OR` equality condition (`column = value`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").where("role", "admin").orWhere("role", "owner");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users")
     *   .where("active", true)
     *   .orWhere((eb) => eb.gte("score", 100));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    orWhere<K extends keyof TableRow & string>(
      column: K,
      value: TableRow[K] | DbExpr<TableRow[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `OR` comparison condition (`column op value`). @since 0.0.0-alpha.2 */
    orWhere<K extends keyof TableRow & string>(
      column: K,
      op: CompareOp,
      value: TableRow[K] | DbExpr<TableRow[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `OR` equality conditions for all non-`undefined` keys in `criteria`. @since 0.0.0-alpha.2 */
    orWhere(criteria: Partial<{ [K in keyof TableRow]: TableRow[K] | undefined }>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `OR` predicate built via `ExprBuilder`. @since 0.0.0-alpha.2 */
    orWhere(fn: (eb: ExprBuilder<TableRow>) => DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `OR` predicate expression or `SqlFragment`. @since 0.0.0-alpha.2 */
    orWhere(predicate: DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add an `OR` comparison on a `DbColumnRef` or `DbExpr`. @since 0.0.0-alpha.2 */
    orWhere(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add one parenthesized `AND (group)` condition built via `ExprBuilder`
     * (DB-18). The callback must return an `eb` expression.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("t")
     *   .where("a", 1)
     *   .whereGroup((eb) => eb.or(eb.eq("b", 2), eb.eq("c", 3)));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.23
     */
    whereGroup(fn: (eb: ExprBuilder<TableRow>) => DbExpr<boolean>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add one parenthesized `OR (group)` condition built via `ExprBuilder` (DB-18). @since 0.0.0-alpha.23 */
    orWhereGroup(fn: (eb: ExprBuilder<TableRow>) => DbExpr<boolean>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column IN (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").whereIn("status", ["active", "trial"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const paidUsers = select("orders").select("user_id").where("status", "paid");
     * const q = select("users").whereIn(col("users", "id"), paidUsers);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereIn<K extends keyof TableRow & string>(
      column: K,
      values: readonly (TableRow[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `AND lhs IN (...)`. @since 0.0.0-alpha.2 */
    whereIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column NOT IN (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").whereNotIn("role", ["banned", "deleted"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const suspended = select("suspensions").select("user_id");
     * const q = select("users").whereNotIn(col("users", "id"), suspended);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotIn<K extends keyof TableRow & string>(
      column: K,
      values: readonly (TableRow[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `AND lhs NOT IN (...)`. @since 0.0.0-alpha.2 */
    whereNotIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column IS NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").whereNull("deleted_at");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNull(column: (keyof TableRow & string) | DbColumnRef | DbExpr<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column IS NOT NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").whereNotNull("email_verified_at");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotNull(column: (keyof TableRow & string) | DbColumnRef | DbExpr<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column BETWEEN low AND high`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").whereBetween("total", 50, 200);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const q = select("orders").whereBetween(col("orders", "created_day"), "2026-01-01", "2026-12-31");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereBetween<K extends keyof TableRow & string>(
      column: K,
      low: TableRow[K] | DbTypedParam,
      high: TableRow[K] | DbTypedParam,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `AND lhs BETWEEN low AND high`. @since 0.0.0-alpha.2 */
    whereBetween(
      column: DbColumnRef | DbExpr<unknown>,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column NOT BETWEEN low AND high`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("events").whereNotBetween("priority", 1, 2);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const q = select("events").whereNotBetween(col("events", "score"), 0, 10);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotBetween<K extends keyof TableRow & string>(
      column: K,
      low: TableRow[K] | DbTypedParam,
      high: TableRow[K] | DbTypedParam,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `AND lhs NOT BETWEEN low AND high`. @since 0.0.0-alpha.2 */
    whereNotBetween(
      column: DbColumnRef | DbExpr<unknown>,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND column LIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").whereLike("email", "%@example.com");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const q = select("users").whereLike(col("users", "name"), "Ada%");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereLike<K extends keyof TableRow & string>(column: K, pattern: string): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add `AND lhs LIKE pattern`. @since 0.0.0-alpha.2 */
    whereLike(column: DbColumnRef | DbExpr<unknown>, pattern: string): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add dialect-portable case-insensitive `AND column ILIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").whereILike("name", "%ada%");
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { col, select } from "vael:db";
     *
     * const q = select("users").whereILike(col("users", "email"), "%@EXAMPLE.COM");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereILike<K extends keyof TableRow & string>(column: K, pattern: string): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Add dialect-portable case-insensitive `AND lhs ILIKE pattern`. @since 0.0.0-alpha.2 */
    whereILike(column: DbColumnRef | DbExpr<unknown>, pattern: string): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add `AND EXISTS (subquery)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const paid = select("orders").select("id").where("status", "paid");
     * const q = select("users").whereExists(paid);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereExists(subquery: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Conditionally transform this builder when `condition` is truthy.
     *
     * @throws {TypeError} when `callback` is not a function.
     * @throws {DbError} (`"INVALID_PARAM"`) when a callback-built clause is invalid.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const roleFilter: string | undefined = "admin";
     * const q = select("users").when(roleFilter, (qb) => qb.where("role", roleFilter!));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    when<NextSelectedRow = SelectedRow>(
      condition: unknown,
      apply: (q: SelectBuilder<DB, T, TableRow, SelectedRow>) => SelectBuilder<DB, T, TableRow, NextSelectedRow>,
    ): SelectBuilder<DB, T, TableRow, NextSelectedRow>;
    /**
     * Add an `INNER JOIN table ON ...` clause.
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").join("orders", "users.id", "orders.user_id");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").join("orders", (eb) =>
     *   eb.and(eb.eq(eb.col("users", "id"), eb.col("orders", "user_id")), eb.eq(eb.col("orders", "paid"), true)),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    join(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /** Add an `INNER JOIN table ON lhs = rhs` clause where both `lhs` and `rhs` are column refs/expressions. @since 0.0.0-alpha.2 */
    join(
      table: string | DbTableRef,
      lhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
      rhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /**
     * Add an `INNER JOIN table ON ...` clause.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").innerJoin("profiles", "users.id", "profiles.user_id");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").innerJoin("profiles", (eb) =>
     *   eb.eq(eb.col("users", "id"), eb.col("profiles", "user_id")),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    innerJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /** Add an `INNER JOIN table ON lhs = rhs` clause where both `lhs` and `rhs` are column refs/expressions. @since 0.0.0-alpha.2 */
    innerJoin(
      table: string | DbTableRef,
      lhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
      rhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /**
     * Add a `LEFT JOIN table ON ...` clause.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").leftJoin("profiles", "users.id", "profiles.user_id");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").leftJoin("profiles", (eb) =>
     *   eb.eq(eb.col("users", "id"), eb.col("profiles", "user_id")),
     * );
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    leftJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /** Add a `LEFT JOIN table ON lhs = rhs` clause where both `lhs` and `rhs` are column refs/expressions. @since 0.0.0-alpha.2 */
    leftJoin(
      table: string | DbTableRef,
      lhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
      rhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /**
     * Add a `RIGHT JOIN table ON ...` clause.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").rightJoin("users", "orders.user_id", "users.id");
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders").rightJoin("users", (eb) =>
     *   eb.eq(eb.col("orders", "user_id"), eb.col("users", "id")),
     * );
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    rightJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /** Add a `RIGHT JOIN table ON lhs = rhs` clause where both `lhs` and `rhs` are column refs/expressions. @since 0.0.0-alpha.2 */
    rightJoin(
      table: string | DbTableRef,
      lhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
      rhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /**
     * Add a `FULL OUTER JOIN table ON ...` clause (unsupported on SQLite/MySQL/MariaDB).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("left_items").fullJoin("right_items", "left_items.key", "right_items.key");
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("left_items").fullJoin("right_items", (eb) =>
     *   eb.eq(eb.col("left_items", "key"), eb.col("right_items", "key")),
     * );
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    fullJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /** Add a `FULL OUTER JOIN table ON lhs = rhs` clause where both `lhs` and `rhs` are column refs/expressions. @since 0.0.0-alpha.2 */
    fullJoin(
      table: string | DbTableRef,
      lhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
      rhs: string | DbColumnRef | DbExpr<unknown> | SqlFragment,
    ): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /**
     * Add a `CROSS JOIN table` clause.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("sizes").crossJoin("colors");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    crossJoin(table: string | DbTableRef): SelectBuilder<DB, T, DbRow, JoinSelectedRow<TableRow, SelectedRow>>;
    /**
     * Append `GROUP BY` columns or expressions.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { func, select } from "vael:db";
     *
     * const q = select("orders").select({ user_id: "user_id", total: func("SUM", "cents") }).groupBy("user_id");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { func, select } from "vael:db";
     *
     * const q = select("orders").select({ n: func("COUNT", "*") }).groupBy(["country", "currency"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    groupBy(
      ...columns: readonly ((keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment)[]
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Append `GROUP BY` columns or expressions from an array. @since 0.0.0-alpha.2 */
    groupBy(
      columns: readonly ((keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment)[],
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add an `AND` `HAVING` predicate.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("orders")
     *   .select("user_id")
     *   .groupBy("user_id")
     *   .having((eb) => eb.gte(eb.countAll(), 5));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    having(
      predicate: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<TableRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Append an `ORDER BY` term with optional direction and nulls placement (`SQLite`/`PostgreSQL`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").orderBy("created_at", "desc");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").orderBy("last_login", { dir: "desc", nulls: "last" });
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    orderBy(
      column: (keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment,
      dir?: "asc" | "desc",
      opts?: { readonly nulls?: "first" | "last" },
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /** Append an `ORDER BY` term with an options object (`{ dir, nulls }`). @since 0.0.0-alpha.2 */
    orderBy(
      column: (keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment,
      opts: { readonly dir?: "asc" | "desc"; readonly nulls?: "first" | "last" },
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Append `ORDER BY column ASC` with optional nulls placement (`SQLite`/`PostgreSQL`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").orderAsc("name", { nulls: "last" });
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    orderAsc(
      column: (keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment,
      opts?: { readonly nulls?: "first" | "last" },
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Append `ORDER BY column DESC` with optional nulls placement (`SQLite`/`PostgreSQL`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("posts").orderDesc("published_at", { nulls: "last" });
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    orderDesc(
      column: (keyof TableRow & string) | DbExpr | DbColumnRef | SqlFragment,
      opts?: { readonly nulls?: "first" | "last" },
    ): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Set `LIMIT count`.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").orderDesc("id").limit(25);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    limit(count: number): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Set `OFFSET count`.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").orderAsc("id").limit(20).offset(40);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    offset(count: number): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Set both `LIMIT` and `OFFSET` in one call.
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").orderAsc("id").page(25, 50);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    page(limit: number, offset: number): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add row-level `FOR UPDATE` locking (`"update" | "skipLocked" | "nowait"`).
     * Unsupported on SQLite and MSSQL (`DbError` `DATABASE` / `Unsupported`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("jobs").where("status", "queued").limit(1).forUpdate("skipLocked");
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    forUpdate(mode?: "update" | "skipLocked" | "nowait"): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Add row-level `FOR SHARE` / `LOCK IN SHARE MODE` locking.
     * Unsupported on SQLite and MSSQL (`DbError` `DATABASE` / `Unsupported`).
     *
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("accounts").where("id", 1).forShare();
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    forShare(): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Combine with another query using `UNION`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("leads").select("email").union(select("users").select("email"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    union(other: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Combine with another query using `UNION ALL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("events_2025").select("id").unionAll(select("events_2026").select("id"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    unionAll(other: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Combine with another query using `INTERSECT`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("pro_users").select("user_id").intersect(select("beta_users").select("user_id"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    intersect(other: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Combine with another query using `EXCEPT`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { select } from "vael:db";
     *
     * const q = select("users").select("id").except(select("banned_users").select("user_id"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    except(other: AnySelectBuilder<unknown>): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Merge per-query execution options (`maxRows`, `maxBytes`, `timeoutMs`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.from("events").options({ maxRows: 5000 }).all();
     * console.log(rows.length);
     * ```
     * @since 0.0.0-alpha.2
     */
    options(opts: DbQueryOptions): SelectBuilder<DB, T, TableRow, SelectedRow>;
    /**
     * Fetch the scalar value of `column` from the first matching row.
     *
     * Returns `null` both when zero rows matched and when the matched row's
     * column value is SQL `NULL` (use `.first()` if you need to distinguish the two).
     *
     * @param column Column name or alias present in `SelectedRow`.
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const email = await db.from("users").where("id", 1).value("email");
     * console.log(email);
     * ```
     * @example
     * ```ts
     * import { col, openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const name = await db.from("users").where("id", 1).value(col("users", "name"));
     * console.log(name);
     * ```
     * @since 0.0.0-alpha.2
     */
    value<K extends keyof SelectedRow & string>(column: K): Promise<SelectedRow[K] | null>;
    /**
     * Fetch the scalar value of a `DbColumnRef` from the first matching row
     * (returns `null` both when zero rows matched and when the value is SQL `NULL`).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @since 0.0.0-alpha.2
     */
    value(column: DbColumnRef): Promise<unknown>;
    /**
     * Fetch an array of scalar values for `column` across all matching rows.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const ids = await db.from("users").where("active", true).pluck("id");
     * console.log(ids);
     * ```
     * @example
     * ```ts
     * import { col, openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const names = await db.from("users").pluck(col("users", "name"));
     * console.log(names);
     * ```
     * @since 0.0.0-alpha.2
     */
    pluck<K extends keyof SelectedRow & string>(column: K): Promise<SelectedRow[K][]>;
    /** Fetch an array of scalar values for a `DbColumnRef` across all matching rows. @since 0.0.0-alpha.2 */
    pluck(column: DbColumnRef): Promise<unknown[]>;
  }

  /**
   * Immutable fluent `INSERT` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export interface InsertBuilder<
    DB = DbSchema,
    T extends string = string,
    Row = DbRowFor<DB, T>,
    ReturningRow = never,
  > extends AnyMutationBuilder<ReturningRow> {
    /**
     * Append one or more rows to insert. Keys set to `undefined` are omitted
     * so database `DEFAULT` values apply, while `null` explicitly binds SQL `NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"` / `InsertArityMismatch`) when row objects are invalid or multi-row columns mismatch.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.insertInto("users").values({ name: "Ada", role: "admin" }).execute();
     * ```
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.insertInto("users").values([{ name: "Ada" }, { name: "Grace" }]).execute();
     * ```
     * @since 0.0.0-alpha.2
     */
    values(
      rowOrRows:
        | Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam<Row[K]> | undefined }>
        | readonly Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam<Row[K]> | undefined }>[],
      opts?: {
        /**
         * Split execution into statements of at most `chunk` rows inside one
         * transaction (DB-03). `execute()` is the only chunked path (no
         * `returning()`); a single statement is additionally capped by the
         * AST/parameter budgets, so very wide rows may execute in smaller
         * statements than `chunk`. Without `chunk`, an oversized insert
         * throws `INVALID_PARAM` with `reason: "InsertArityLimit"`.
         * @since 0.0.0-alpha.23
         */
        readonly chunk?: number;
      },
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    /**
     * Shorthand for `onConflict(conflictTarget, { action: "update", columns: updateColumns })`.
     *
     * Supported on SQLite and PostgreSQL; rejects MySQL/MariaDB/MSSQL with
     * `DbError` (`DATABASE` / `Unsupported`) — use `onDuplicateKeyUpdate()` on MySQL/MariaDB.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db
     *   .insertInto("settings")
     *   .values({ key: "theme", value: "dark" })
     *   .upsert(["key"], ["value"])
     *   .execute();
     * ```
     * @since 0.0.0-alpha.2
     */
    upsert(
      conflictTarget: readonly (keyof Row & string)[],
      updateColumns: readonly (keyof Row & string)[],
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    /**
     * Configure `ON CONFLICT (...) DO NOTHING` or `DO UPDATE SET ...`.
     *
     * Supported on SQLite and PostgreSQL; rejects MySQL/MariaDB/MSSQL with
     * `DbError` (`DATABASE` / `Unsupported`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { insertInto } from "vael:db";
     *
     * const q = insertInto("tags")
     *   .values({ slug: "ts", label: "TypeScript" })
     *   .onConflict(["slug"], { action: "ignore" });
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { insertInto, sql } from "vael:db";
     *
     * const q = insertInto("counters")
     *   .values({ name: "views", count: 1 })
     *   .onConflict(["name"], {
     *     action: "update",
     *     set: { count: sql`counters.count + excluded.count` },
     *   });
     * console.log(q.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    onConflict(
      conflictTarget: readonly (keyof Row & string)[],
      config:
        | { readonly action: "ignore" }
        | {
            readonly action: "update";
            readonly columns?: readonly (keyof Row & string)[];
            readonly set?:
              | Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam<Row[K]> | undefined }>
              | Record<string, DbExpr | DbColumnRef | SqlFragment | DbParamValue>;
          },
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    /**
     * Emit MySQL/MariaDB `INSERT IGNORE INTO ...`.
     * Rejects other dialects with `DbError` (`DATABASE` / `Unsupported`).
     *
     * @example
     * ```ts
     * import { insertInto } from "vael:db";
     *
     * const q = insertInto("tags").values({ slug: "sql" }).insertIgnore();
     * console.log(q.toSql("mysql"));
     * ```
     * @since 0.0.0-alpha.2
     */
    insertIgnore(): InsertBuilder<DB, T, Row, ReturningRow>;
    /**
     * Emit MySQL/MariaDB `ON DUPLICATE KEY UPDATE ...`.
     * Rejects other dialects with `DbError` (`DATABASE` / `Unsupported`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { insertInto } from "vael:db";
     *
     * const q = insertInto("settings")
     *   .values({ key: "theme", value: "light" })
     *   .onDuplicateKeyUpdate(["value"]);
     * console.log(q.toSql("mysql"));
     * ```
     * @since 0.0.0-alpha.2
     */
    onDuplicateKeyUpdate(
      assignments:
        | readonly (keyof Row & string)[]
        | Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam<Row[K]> | undefined }>
        | Record<string, DbExpr | DbColumnRef | SqlFragment | DbParamValue>,
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    /**
     * Emit `RETURNING` (or MSSQL `OUTPUT INSERTED`) for one or more columns.
     * Note: MySQL does not support `INSERT ... RETURNING`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const row = await db.insertInto("users").values({ name: "Ada" }).returning("id", "name").one();
     * console.log(row.id, row.name);
     * ```
     * @example
     * ```ts
     * import { insertInto } from "vael:db";
     *
     * const q = insertInto("users").values({ name: "Ada" }).returning(["id", "created_at"]);
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { col, insertInto } from "vael:db";
     *
     * const q = insertInto("users").values({ name: "Ada" }).returning(col("id"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    returning<K extends keyof Row & string>(
      first: K,
      ...rest: readonly K[]
    ): InsertBuilder<DB, T, Row, Pick<Row, K>>;
    /** Emit `RETURNING` for a non-empty array of columns. @since 0.0.0-alpha.2 */
    returning<K extends keyof Row & string>(
      columns: readonly [K, ...K[]],
    ): InsertBuilder<DB, T, Row, Pick<Row, K>>;
    /** Emit `RETURNING` for columns, expressions, `DbColumnRef`s, or `SqlFragment`s. @since 0.0.0-alpha.2 */
    returning(
      first: (keyof Row & string) | DbExpr | DbColumnRef | SqlFragment,
      ...rest: readonly ((keyof Row & string) | DbExpr | DbColumnRef | SqlFragment)[]
    ): InsertBuilder<DB, T, Row, DbRow>;
    /**
     * Emit `RETURNING *` (or MSSQL `OUTPUT INSERTED.*`).
     *
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const inserted = await db.insertInto("users").values({ name: "Ada" }).returningAll().one();
     * console.log(inserted);
     * ```
     * @since 0.0.0-alpha.2
     */
    returningAll(): InsertBuilder<DB, T, Row, Row>;
    /**
     * Merge per-query execution options (`maxRows`, `maxBytes`, `timeoutMs`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db
     *   .insertInto("items")
     *   .values([{ name: "a" }, { name: "b" }])
     *   .returningAll()
     *   .options({ maxRows: 100 })
     *   .all();
     * console.log(rows.length);
     * ```
     * @since 0.0.0-alpha.2
     */
    options(opts: DbQueryOptions): InsertBuilder<DB, T, Row, ReturningRow>;
    /**
     * Execute with `RETURNING` and return all inserted rows (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db
     *   .insertInto("users")
     *   .values([{ name: "Ada" }, { name: "Grace" }])
     *   .returning("id", "name")
     *   .all();
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    all(): [ReturningRow] extends [never] ? never : Promise<ReturningRow[]>;
    /**
     * Execute with `RETURNING` and return the first inserted row or `null` (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const first = await db.insertInto("users").values({ name: "Ada" }).returningAll().first();
     * console.log(first);
     * ```
     * @since 0.0.0-alpha.2
     */
    first(): [ReturningRow] extends [never] ? never : Promise<ReturningRow | null>;
    /**
     * Execute with `RETURNING` and expect one inserted row (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CARDINALITY"` / `NoRows` or `TooManyRows`, `"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) unless exactly 1 row matches or on query failure.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.insertInto("users").values({ name: "Ada" }).returning("id").one();
     * console.log(user.id);
     * ```
     * @since 0.0.0-alpha.2
     */
    one(): [ReturningRow] extends [never] ? never : Promise<ReturningRow>;
  }

  /**
   * Immutable fluent `UPDATE` query builder (requires `.where(...)` or `.unfiltered()`
   * to prevent accidental full-table updates).
   *
   * @since 0.0.0-alpha.2
   */
  export interface UpdateBuilder<
    DB = DbSchema,
    T extends string = string,
    Row = DbRowFor<DB, T>,
    ReturningRow = never,
  > extends AnyMutationBuilder<ReturningRow> {
    /**
     * Assign multiple columns (`undefined` keys are skipped for PATCH semantics;
     * `null` explicitly sets SQL `NULL`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.update("users").set({ name: "Ada Lovelace", bio: null }).where("id", 1).execute();
     * ```
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.update("users").set("active", false).where("id", 1).execute();
     * ```
     * @since 0.0.0-alpha.2
     */
    set(
      values: Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam<Row[K]> | undefined }>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Assign a single column (`undefined` is a no-op; `null` sets SQL `NULL`). @since 0.0.0-alpha.2 */
    set<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam<Row[K]> | undefined,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add an `AND` equality condition (`column = value`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("active", false).where("role", "guest").where("age", "<", 18);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("verified", true).where({ id: 7, active: true });
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, update } from "vael:db";
     *
     * const q = update("users")
     *   .set("archived", true)
     *   .where((eb) => eb.isNull("deleted_at"))
     *   .where(col("users", "id"), "=", 7);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    where<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` comparison condition (`column op value`). @since 0.0.0-alpha.2 */
    where<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND` equality conditions for all non-`undefined` keys in `criteria`. @since 0.0.0-alpha.2 */
    where(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` predicate built via `ExprBuilder`. @since 0.0.0-alpha.2 */
    where(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` predicate expression or `SqlFragment`. @since 0.0.0-alpha.2 */
    where(predicate: DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` comparison on a `DbColumnRef` or `DbExpr`. @since 0.0.0-alpha.2 */
    where(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add an `OR` equality condition (`column = value`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("active", false).where("role", "guest").orWhere("role", "temp");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("flagged", true).where("warnings", ">=", 3).orWhere((eb) => eb.eq("banned", true));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    orWhere<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` comparison condition (`column op value`). @since 0.0.0-alpha.2 */
    orWhere<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add `OR` equality conditions for all non-`undefined` keys in `criteria`. @since 0.0.0-alpha.2 */
    orWhere(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` predicate built via `ExprBuilder`. @since 0.0.0-alpha.2 */
    orWhere(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` predicate expression or `SqlFragment`. @since 0.0.0-alpha.2 */
    orWhere(predicate: DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` comparison on a `DbColumnRef` or `DbExpr`. @since 0.0.0-alpha.2 */
    orWhere(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add one parenthesized `AND (group)` condition built via `ExprBuilder` (DB-18). @since 0.0.0-alpha.23 */
    whereGroup(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean>): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add one parenthesized `OR (group)` condition built via `ExprBuilder` (DB-18). @since 0.0.0-alpha.23 */
    orWhereGroup(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean>): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column IN (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("active", false).whereIn("id", [1, 2, 3]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select, update } from "vael:db";
     *
     * const stale = select("sessions").select("user_id").where("expired", true);
     * const q = update("users").set("online", false).whereIn(col("id"), stale);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs IN (...)`. @since 0.0.0-alpha.2 */
    whereIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column NOT IN (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("tier", "free").whereNotIn("role", ["admin", "staff"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, select, update } from "vael:db";
     *
     * const keep = select("vip_users").select("user_id");
     * const q = update("users").set("archived", true).whereNotIn(col("id"), keep);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs NOT IN (...)`. @since 0.0.0-alpha.2 */
    whereNotIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column IS NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("role", "member").whereNull("role");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNull(column: (keyof Row & string) | DbColumnRef | DbExpr<unknown>): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column IS NOT NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("active", false).whereNotNull("deleted_at");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotNull(column: (keyof Row & string) | DbColumnRef | DbExpr<unknown>): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column BETWEEN low AND high`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("orders").set("status", "review").whereBetween("total", 1000, 5000);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, update } from "vael:db";
     *
     * const q = update("orders").set("flagged", true).whereBetween(col("risk"), 70, 100);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereBetween<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbTypedParam,
      high: Row[K] | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs BETWEEN low AND high`. @since 0.0.0-alpha.2 */
    whereBetween(
      column: DbColumnRef | DbExpr<unknown>,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column LIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("verified", false).whereLike("email", "%@temp.invalid");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, update } from "vael:db";
     *
     * const q = update("users").set("group_name", "legacy").whereLike(col("username"), "old_%");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereLike<K extends keyof Row & string>(column: K, pattern: string): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs LIKE pattern`. @since 0.0.0-alpha.2 */
    whereLike(column: DbColumnRef | DbExpr<unknown>, pattern: string): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add dialect-portable case-insensitive `AND column ILIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("blocked", true).whereILike("email", "%@spam.test");
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { col, update } from "vael:db";
     *
     * const q = update("users").set("role", "guest").whereILike(col("name"), "test%");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereILike<K extends keyof Row & string>(column: K, pattern: string): UpdateBuilder<DB, T, Row, ReturningRow>;
    /** Add dialect-portable case-insensitive `AND lhs ILIKE pattern`. @since 0.0.0-alpha.2 */
    whereILike(column: DbColumnRef | DbExpr<unknown>, pattern: string): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Conditionally transform this builder when `condition` is truthy.
     *
     * @throws {TypeError} when `callback` is not a function.
     * @throws {DbError} (`"INVALID_PARAM"`) when a callback-built clause is invalid.
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const tenantId: string | undefined = "t1";
     * const q = update("users")
     *   .set("active", false)
     *   .where("id", 42)
     *   .when(tenantId, (qb) => qb.where("tenant_id", tenantId!));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    when(
      condition: unknown,
      apply: (q: UpdateBuilder<DB, T, Row, ReturningRow>) => UpdateBuilder<DB, T, Row, ReturningRow>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Explicitly allow an `UPDATE` with no `WHERE` clause (full-table update).
     * Without `.where(...)` or `.unfiltered()`, rendering rejects with `reason === "MissingWhereClause"`.
     *
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("sessions").set("revoked", true).unfiltered();
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    unfiltered(): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Emit `RETURNING` (or MSSQL `OUTPUT INSERTED`) for one or more columns.
     * Note: MySQL/MariaDB do not support `UPDATE ... RETURNING`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const updated = await db.update("users").set("active", true).where("id", 1).returning("id", "active").one();
     * console.log(updated);
     * ```
     * @example
     * ```ts
     * import { update } from "vael:db";
     *
     * const q = update("users").set("active", true).where("id", 1).returning(["id", "updated_at"]);
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { col, update } from "vael:db";
     *
     * const q = update("users").set("active", true).where("id", 1).returning(col("id"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    returning<K extends keyof Row & string>(
      first: K,
      ...rest: readonly K[]
    ): UpdateBuilder<DB, T, Row, Pick<Row, K>>;
    /** Emit `RETURNING` for a non-empty array of columns. @since 0.0.0-alpha.2 */
    returning<K extends keyof Row & string>(
      columns: readonly [K, ...K[]],
    ): UpdateBuilder<DB, T, Row, Pick<Row, K>>;
    /** Emit `RETURNING` for columns, expressions, `DbColumnRef`s, or `SqlFragment`s. @since 0.0.0-alpha.2 */
    returning(
      first: (keyof Row & string) | DbExpr | DbColumnRef | SqlFragment,
      ...rest: readonly ((keyof Row & string) | DbExpr | DbColumnRef | SqlFragment)[]
    ): UpdateBuilder<DB, T, Row, DbRow>;
    /**
     * Emit `RETURNING *` (or MSSQL `OUTPUT INSERTED.*`).
     *
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const updated = await db.update("users").set("name", "Ada").where("id", 1).returningAll().first();
     * console.log(updated);
     * ```
     * @since 0.0.0-alpha.2
     */
    returningAll(): UpdateBuilder<DB, T, Row, Row>;
    /**
     * Merge per-query execution options (`maxRows`, `maxBytes`, `timeoutMs`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db
     *   .update("users")
     *   .set("active", false)
     *   .where("role", "guest")
     *   .returning("id")
     *   .options({ maxRows: 500 })
     *   .all();
     * console.log(rows.length);
     * ```
     * @since 0.0.0-alpha.2
     */
    options(opts: DbQueryOptions): UpdateBuilder<DB, T, Row, ReturningRow>;
    /**
     * Execute with `RETURNING` and return all updated rows (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.update("users").set("tier", "pro").where("active", true).returning("id").all();
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    all(): [ReturningRow] extends [never] ? never : Promise<ReturningRow[]>;
    /**
     * Execute with `RETURNING` and return the first updated row or `null` (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const row = await db.update("users").set("name", "Ada").where("id", 1).returningAll().first();
     * console.log(row);
     * ```
     * @since 0.0.0-alpha.2
     */
    first(): [ReturningRow] extends [never] ? never : Promise<ReturningRow | null>;
    /**
     * Execute with `RETURNING` and expect one updated row (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CARDINALITY"` / `NoRows` or `TooManyRows`, `"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) unless exactly 1 row matches or on query failure.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const row = await db.update("users").set("name", "Ada").where("id", 1).returning("id").one();
     * console.log(row.id);
     * ```
     * @since 0.0.0-alpha.2
     */
    one(): [ReturningRow] extends [never] ? never : Promise<ReturningRow>;
  }

  /**
   * Immutable fluent `DELETE` query builder (requires `.where(...)` or `.unfiltered()`
   * to prevent accidental full-table deletes).
   *
   * @since 0.0.0-alpha.2
   */
  export interface DeleteBuilder<
    DB = DbSchema,
    T extends string = string,
    Row = DbRowFor<DB, T>,
    ReturningRow = never,
  > extends AnyMutationBuilder<ReturningRow> {
    /**
     * Add an `AND` equality condition (`column = value`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions").where("user_id", 42).where("revoked", true);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions").where({ user_id: 42, expired: true });
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions")
     *   .where((eb) => eb.lt("expires_at", "2026-01-01"))
     *   .where(col("sessions", "revoked"), "=", true);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    where<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` comparison condition (`column op value`). @since 0.0.0-alpha.2 */
    where<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND` equality conditions for all non-`undefined` keys in `criteria`. @since 0.0.0-alpha.2 */
    where(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` predicate built via `ExprBuilder`. @since 0.0.0-alpha.2 */
    where(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` predicate expression or `SqlFragment`. @since 0.0.0-alpha.2 */
    where(predicate: DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `AND` comparison on a `DbColumnRef` or `DbExpr`. @since 0.0.0-alpha.2 */
    where(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add an `OR` equality condition (`column = value`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions").where("revoked", true).orWhere("expired", true);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("tokens")
     *   .where("used", true)
     *   .orWhere((eb) => eb.lt("expires_at", "2026-01-01"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    orWhere<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` comparison condition (`column op value`). @since 0.0.0-alpha.2 */
    orWhere<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | SqlFragment | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add `OR` equality conditions for all non-`undefined` keys in `criteria`. @since 0.0.0-alpha.2 */
    orWhere(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` predicate built via `ExprBuilder`. @since 0.0.0-alpha.2 */
    orWhere(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` predicate expression or `SqlFragment`. @since 0.0.0-alpha.2 */
    orWhere(predicate: DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add an `OR` comparison on a `DbColumnRef` or `DbExpr`. @since 0.0.0-alpha.2 */
    orWhere(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef | SqlFragment,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add one parenthesized `AND (group)` condition built via `ExprBuilder` (DB-18). @since 0.0.0-alpha.23 */
    whereGroup(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean>): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add one parenthesized `OR (group)` condition built via `ExprBuilder` (DB-18). @since 0.0.0-alpha.23 */
    orWhereGroup(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean>): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column IN (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions").whereIn("id", ["s1", "s2"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom, select } from "vael:db";
     *
     * const inactiveUsers = select("users").select("id").where("active", false);
     * const q = deleteFrom("sessions").whereIn(col("user_id"), inactiveUsers);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs IN (...)`. @since 0.0.0-alpha.2 */
    whereIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column NOT IN (...)`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("jobs").whereNotIn("status", ["running", "queued"]);
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom, select } from "vael:db";
     *
     * const pinned = select("pinned_items").select("item_id");
     * const q = deleteFrom("cache_items").whereNotIn(col("id"), pinned);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | AnySelectBuilder<unknown>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs NOT IN (...)`. @since 0.0.0-alpha.2 */
    whereNotIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | AnySelectBuilder<unknown>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column IS NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("drafts").whereNull("published_at");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNull(column: (keyof Row & string) | DbColumnRef | DbExpr<unknown>): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column IS NOT NULL`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("users").whereNotNull("deleted_at");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereNotNull(column: (keyof Row & string) | DbColumnRef | DbExpr<unknown>): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column BETWEEN low AND high`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("audit_logs").whereBetween("created_day", "2020-01-01", "2020-12-31");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("audit_logs").whereBetween(col("seq"), 1, 1000);
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereBetween<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbTypedParam,
      high: Row[K] | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs BETWEEN low AND high`. @since 0.0.0-alpha.2 */
    whereBetween(
      column: DbColumnRef | DbExpr<unknown>,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add `AND column LIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("temp_keys").whereLike("key", "tmp:%");
     * console.log(q.toSql("sqlite"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("temp_keys").whereLike(col("scope"), "test_%");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereLike<K extends keyof Row & string>(column: K, pattern: string): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add `AND lhs LIKE pattern`. @since 0.0.0-alpha.2 */
    whereLike(column: DbColumnRef | DbExpr<unknown>, pattern: string): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Add dialect-portable case-insensitive `AND column ILIKE pattern`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("invites").whereILike("email", "%@example.invalid");
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("invites").whereILike(col("code"), "dev-%");
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    whereILike<K extends keyof Row & string>(column: K, pattern: string): DeleteBuilder<DB, T, Row, ReturningRow>;
    /** Add dialect-portable case-insensitive `AND lhs ILIKE pattern`. @since 0.0.0-alpha.2 */
    whereILike(column: DbColumnRef | DbExpr<unknown>, pattern: string): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Conditionally transform this builder when `condition` is truthy.
     *
     * @throws {TypeError} when `callback` is not a function.
     * @throws {DbError} (`"INVALID_PARAM"`) when a callback-built clause is invalid.
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const orgId: string | undefined = "org-1";
     * const q = deleteFrom("sessions")
     *   .where("expired", true)
     *   .when(orgId, (qb) => qb.where("org_id", orgId!));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    when(
      condition: unknown,
      apply: (q: DeleteBuilder<DB, T, Row, ReturningRow>) => DeleteBuilder<DB, T, Row, ReturningRow>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Explicitly allow a `DELETE` with no `WHERE` clause (full-table delete).
     * Without `.where(...)` or `.unfiltered()`, rendering rejects with `reason === "MissingWhereClause"`.
     *
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("staging_rows").unfiltered();
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    unfiltered(): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Emit `RETURNING` (or MSSQL `OUTPUT DELETED`) for one or more columns.
     * Note: MySQL does not support `DELETE ... RETURNING`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const deleted = await db.deleteFrom("sessions").where("expired", true).returning("id").all();
     * console.log(deleted);
     * ```
     * @example
     * ```ts
     * import { deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions").where("expired", true).returning(["id", "user_id"]);
     * console.log(q.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { col, deleteFrom } from "vael:db";
     *
     * const q = deleteFrom("sessions").where("expired", true).returning(col("id"));
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    returning<K extends keyof Row & string>(
      first: K,
      ...rest: readonly K[]
    ): DeleteBuilder<DB, T, Row, Pick<Row, K>>;
    /** Emit `RETURNING` for a non-empty array of columns. @since 0.0.0-alpha.2 */
    returning<K extends keyof Row & string>(
      columns: readonly [K, ...K[]],
    ): DeleteBuilder<DB, T, Row, Pick<Row, K>>;
    /** Emit `RETURNING` for columns, expressions, `DbColumnRef`s, or `SqlFragment`s. @since 0.0.0-alpha.2 */
    returning(
      first: (keyof Row & string) | DbExpr | DbColumnRef | SqlFragment,
      ...rest: readonly ((keyof Row & string) | DbExpr | DbColumnRef | SqlFragment)[]
    ): DeleteBuilder<DB, T, Row, DbRow>;
    /**
     * Emit `RETURNING *` (or MSSQL `OUTPUT DELETED.*`).
     *
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const removed = await db.deleteFrom("users").where("id", 9).returningAll().first();
     * console.log(removed);
     * ```
     * @since 0.0.0-alpha.2
     */
    returningAll(): DeleteBuilder<DB, T, Row, Row>;
    /**
     * Merge per-query execution options (`maxRows`, `maxBytes`, `timeoutMs`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db
     *   .deleteFrom("logs")
     *   .where("archived", true)
     *   .returning("id")
     *   .options({ maxRows: 1000 })
     *   .all();
     * console.log(rows.length);
     * ```
     * @since 0.0.0-alpha.2
     */
    options(opts: DbQueryOptions): DeleteBuilder<DB, T, Row, ReturningRow>;
    /**
     * Execute with `RETURNING` and return all deleted rows (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const deleted = await db.deleteFrom("tokens").where("revoked", true).returning("id").all();
     * console.log(deleted);
     * ```
     * @since 0.0.0-alpha.2
     */
    all(): [ReturningRow] extends [never] ? never : Promise<ReturningRow[]>;
    /**
     * Execute with `RETURNING` and return the first deleted row or `null` (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const popped = await db.deleteFrom("tokens").where("id", 1).returningAll().first();
     * console.log(popped);
     * ```
     * @since 0.0.0-alpha.2
     */
    first(): [ReturningRow] extends [never] ? never : Promise<ReturningRow | null>;
    /**
     * Execute with `RETURNING` and expect one deleted row (`never` unless `.returning*()` was called).
     *
     * @throws {DbError} (`"CARDINALITY"` / `NoRows` or `TooManyRows`, `"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) unless exactly 1 row matches or on query failure.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const removed = await db.deleteFrom("tokens").where("id", 1).returning("id").one();
     * console.log(removed.id);
     * ```
     * @since 0.0.0-alpha.2
     */
    one(): [ReturningRow] extends [never] ? never : Promise<ReturningRow>;
  }

  /**
   * Executable tagged-template query runner returned by `db.sql\`...\`` and `tx.sql\`...\``.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BoundSqlRunner<Row = DbRow> {
    /**
     * Merge per-query execution options (`maxRows`, `maxBytes`, `timeoutMs`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.sql`SELECT id, name FROM users`.options({ maxRows: 250 }).all();
     * console.log(rows.length);
     * ```
     * @since 0.0.0-alpha.2
     */
    options(opts: DbQueryOptions): BoundSqlRunner<Row>;
    /**
     * Render this template for `dialect` (or the bound handle's dialect).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`) when the query AST is incomplete, dialect is invalid, or compilation fails.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rendered = db.sql`SELECT id FROM users WHERE active = ${true}`.toSql("postgres");
     * console.log(rendered.sql, rendered.params);
     * ```
     * @since 0.0.0-alpha.2
     */
    toSql(dialect?: DbDialect): RenderedSql;
    /**
     * Execute the statement without returning rows and return `{ rowsAffected }`.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const res = await db.sql`DELETE FROM sessions WHERE user_id = ${42}`.execute();
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.2
     */
    execute(): Promise<DbExecuteResult>;
    /**
     * Execute and return all rows (bounded by `DbQueryOptions`).
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.sql<{ id: number }>`SELECT id FROM users WHERE active = ${true}`.all();
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    all(): Promise<Row[]>;
    /**
     * Iterate rows in batches (`{ batch }`, default `500`) over one bounded
     * query. Unlike `SelectBuilder.stream()`, a raw fragment cannot be
     * portably paged, so raise `maxRows` via `options()` for larger results.
     *
     * @since 0.0.0-alpha.23
     */
    stream(opts?: DbStreamOptions): AsyncGenerator<Row>;
    /**
     * Execute and return the first row, or `null`.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.sql`SELECT id, name FROM users WHERE id = ${1}`.first();
     * console.log(user);
     * ```
     * @since 0.0.0-alpha.2
     */
    first(): Promise<Row | null>;
    /**
     * Execute and expect a single matching row.
     *
     * @throws {DbError} (`"CARDINALITY"` or `"DATABASE"` `NoRows` / `TooManyRows`) unless 1 row matched.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const row = await db.sql<{ count: number }>`SELECT COUNT(*) AS count FROM users`.one();
     * console.log(row.count);
     * ```
     * @since 0.0.0-alpha.2
     */
    one(): Promise<Row>;
  }

  /**
   * Safe SQL tagged-template helper and rich-type parameter constructors.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SqlTag {
    /**
     * Build a parameterized `SqlFragment` from a tagged template literal.
     *
     * The expanded fragment bounds documented on `SqlFragment`
     * (`4,096` parameters, `16,384` expanded parts, `16 MiB` /
     * `16,777,216` bytes of expanded binary parameters) are enforced
     * at construction, counting nested fragments occurrence-by-occurrence.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) when not called as a tagged template literal or when interpolated values are invalid.
     * @throws {TypeError} when an interpolated `Uint8Array` is a detached or out-of-bounds resizable-`ArrayBuffer` view.
     * @example
     * ```ts
     * import { openSqlite, sql } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const frag = sql`SELECT id, name FROM users WHERE role = ${"admin"}`;
     * const rows = await db.query(frag);
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    (strings: TemplateStringsArray, ...values: readonly unknown[]): SqlFragment;
    /**
     * Construct a quoted identifier reference (`"name"`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT ${sql.ident("display_name")} FROM ${sql.ident("users")}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    ident(name: string): DbColumnRef;
    /**
     * Construct a table-qualified column reference (`"table"."column"`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT ${sql.col("u", "email")} FROM users AS u`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    col(table: string, column: string): DbColumnRef;
    /**
     * Construct a validated raw SQL expression fragment (rejects semicolons and
     * unbalanced parentheses; `?` placeholders must match `params.length`).
     *
     * The expanded fragment bounds documented on `SqlFragment`
     * (`4,096` parameters, `16,384` expanded parts, `16 MiB` /
     * `16,777,216` bytes of expanded binary parameters, counting any
     * `Uint8Array` values in `params` by their byte length) are enforced
     * at construction.
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @throws {TypeError} when a `params` `Uint8Array` is a detached or out-of-bounds resizable-`ArrayBuffer` view.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const filter = sql.raw("age >= ? AND active = ?", [18, true]);
     * const frag = sql`SELECT id FROM users WHERE ${filter}`;
     * console.log(frag.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    raw(sql: string, params?: readonly DbParamValue[]): SqlFragment;
    /**
     * Join fragments, identifiers, or parameter values with `separator` (defaults to `", "`).
     *
     * The expanded fragment bounds documented on `SqlFragment`
     * (`4,096` parameters, `16,384` expanded parts, `16 MiB` /
     * `16,777,216` bytes of expanded binary parameters) are enforced
     * on the joined result, counting each occurrence of a shared
     * sub-fragment separately, so joining the same binary-bearing
     * fragment many times rejects with `INVALID_PARAM` at construction.
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @throws {TypeError} when a joined `Uint8Array` is a detached or out-of-bounds resizable-`ArrayBuffer` view.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT * FROM users WHERE role IN (${sql.join(["admin", "editor"])})`;
     * console.log(frag.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    join(
      parts: readonly (SqlFragment | DbColumnRef | DbTableRef | DbParamValue)[],
      separator?: string,
    ): SqlFragment;
    /**
     * Bind a non-null UUID (canonical string or 16-byte `Uint8Array`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT * FROM accounts WHERE id = ${sql.uuid("550e8400-e29b-41d4-a716-446655440000")}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const maybeId: string | null = null;
     * const frag = sql`UPDATE users SET org_id = ${sql.uuid(maybeId)} WHERE id = ${1}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    uuid(value: string | Uint8Array): DbTypedParam<string>;
    /** Bind a nullable UUID (`null` emits typed SQL `NULL`). @since 0.0.0-alpha.2 */
    uuid(value: string | Uint8Array | null): DbTypedParam<string | null>;
    /**
     * Bind a non-null ISO-8601 `DATE` (`YYYY-MM-DD` string or `Date`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT * FROM invoices WHERE due_date = ${sql.date("2026-06-30")}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const closedOn: Date | null = null;
     * const frag = sql`UPDATE tickets SET closed_on = ${sql.date(closedOn)} WHERE id = ${1}`;
     * console.log(frag.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    date(value: string | Date): DbTypedParam<string>;
    /** Bind a nullable `DATE` (`null` emits typed SQL `NULL`). @since 0.0.0-alpha.2 */
    date(value: string | Date | null): DbTypedParam<string | null>;
    /**
     * Bind a non-null `TIMESTAMP` (ISO-8601 string, `Date`, or Unix microseconds `bigint`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`INSERT INTO events (occurred_at) VALUES (${sql.timestamp(new Date())})`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const deletedAt: string | null = null;
     * const frag = sql`UPDATE items SET deleted_at = ${sql.timestamp(deletedAt)} WHERE id = ${1}`;
     * console.log(frag.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    timestamp(value: string | Date | bigint): DbTypedParam<string>;
    /** Bind a nullable `TIMESTAMP` (`null` emits typed SQL `NULL`). @since 0.0.0-alpha.2 */
    timestamp(value: string | Date | bigint | null): DbTypedParam<string | null>;
    /**
     * Bind a non-null `TIMESTAMPTZ` (ISO-8601 string with offset, `Date`, or Unix microseconds `bigint`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`SELECT * FROM logs WHERE created_at >= ${sql.timestampTz("2026-01-01T00:00:00Z")}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const expiresAt: Date | null = null;
     * const frag = sql`UPDATE tokens SET expires_at = ${sql.timestampTz(expiresAt)} WHERE id = ${1}`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    timestampTz(value: string | Date | bigint): DbTypedParam<string>;
    /** Bind a nullable `TIMESTAMPTZ` (`null` emits typed SQL `NULL`). @since 0.0.0-alpha.2 */
    timestampTz(value: string | Date | bigint | null): DbTypedParam<string | null>;
    /**
     * Bind an exact base-10 `DECIMAL` (`string`, finite `number`, or `bigint`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`INSERT INTO ledger (amount) VALUES (${sql.decimal("199.95")})`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const discount: string | null = null;
     * const frag = sql`UPDATE orders SET discount = ${sql.decimal(discount)} WHERE id = ${1}`;
     * console.log(frag.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    decimal(value: string | number | bigint): DbTypedParam<string>;
    /** Bind a nullable `DECIMAL` (`null` emits typed SQL `NULL`). @since 0.0.0-alpha.2 */
    decimal(value: string | number | bigint | null): DbTypedParam<string | null>;
    /**
     * Bind an RFC 8259 JSON payload (cannot be `undefined`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`, `"PARAMETER"`) on invalid input, Proxy value, or out-of-range typed parameter.
     * @example
     * ```ts
     * import { sql } from "vael:db";
     *
     * const frag = sql`INSERT INTO configs (payload) VALUES (${sql.json({ retries: 3, tags: ["prod"] })})`;
     * console.log(frag.toSql("postgres"));
     * ```
     * @since 0.0.0-alpha.2
     */
    json<T = unknown>(value: T): DbTypedParam<T>;
  }

  /**
   * Shared query-building and execution surface implemented by both
   * `Database<DB>` and `Transaction<DB>`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface DatabaseHandle<DB = DbSchema> {
    /**
     * Native SQL dialect of this handle (`"sqlite" | "postgres" | "mysql" | "mariadb" | "mssql"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly dialect: DbDialect;

    /**
     * Start a fluent `SELECT` query against `table` (a schema table, CTE name, or `DbTableRef`).
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, expression, Proxy object, or option.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.from("users").select("id", "name").where("active", true).all();
     * console.log(rows);
     * ```
     * @example
     * ```ts
     * import { openSqlite, table } from "vael:db";
     *
     * type Schema = { users: { id: number; email: string } };
     * await using db = await openSqlite<Schema>(":memory:");
     * const rows = await db.from(table("users", { as: "u" })).select("id", "email").all();
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    from<T extends (keyof DB & string) | (string & {}) | DbTableRef>(
      table: T,
    ): SelectBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>, ResolveTableRow<DB, T>>;

    /**
     * Start a fluent `INSERT INTO` query against `table`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const created = await db.insertInto("users").values({ name: "Ada" }).returning("id").one();
     * console.log(created.id);
     * ```
     * @since 0.0.0-alpha.2
     */
    insertInto<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): InsertBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>>;

    /**
     * Start a fluent `UPDATE` query against `table`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const res = await db.update("users").set({ active: false }).where("id", 1).execute();
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.2
     */
    update<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): UpdateBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>>;

    /**
     * Start a fluent `DELETE FROM` query against `table`.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const res = await db.deleteFrom("sessions").where("expired", true).execute();
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.2
     */
    deleteFrom<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): DeleteBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>>;

    /**
     * Build an executable parameterized SQL query from a tagged template.
     *
     * @throws {DbError} (`"INVALID_PARAM"`) when not called as a tagged template literal or when interpolated values are invalid.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.sql<{ id: number; name: string }>`
     *   SELECT id, name FROM users WHERE email = ${"ada@example.com"}
     * `.first();
     * console.log(user);
     * ```
     * @example
     * ```ts
     * import { openSqlite, sql } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const res = await db.sql`
     *   INSERT INTO events (id, payload) VALUES (${sql.uuid("550e8400-e29b-41d4-a716-446655440000")}, ${sql.json({ ok: true })})
     * `.execute();
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.2
     */
    sql<Row = DbRow>(
      strings: TemplateStringsArray,
      ...values: readonly unknown[]
    ): BoundSqlRunner<Row>;

    /**
     * Execute a standalone unbound `SelectBuilder` on this handle and return its rows.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on invalid query, closed handle, or database error.
     * @example
     * ```ts
     * import { openSqlite, select } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const q = select("users").select("id", "name").where("active", true);
     * const rows = await db.run(q);
     * console.log(rows);
     * ```
     * @example
     * ```ts
     * import { insertInto, openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const ins = insertInto("users").values({ name: "Ada" });
     * const res = await db.run(ins);
     * console.log(res.rowsAffected);
     * ```
     * @example
     * ```ts
     * import { openSqlite, sql } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const frag = sql`SELECT id, name FROM users WHERE id = ${1}`;
     * const rows = await db.run<{ id: number; name: string }>(frag);
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    run<Row = DbRow>(
      query: AnySelectBuilder<Row>,
      options?: DbQueryOptions,
    ): Promise<Row[]>;
    /**
     * Execute a standalone unbound mutation builder on this handle, returning
     * `DbExecuteResult` unless `.returning*()` was configured.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on invalid query, closed handle, or database error.
     * @since 0.0.0-alpha.2
     */
    run<ReturningRow = never>(
      query: AnyMutationBuilder<ReturningRow>,
      options?: DbQueryOptions,
    ): Promise<[ReturningRow] extends [never] ? DbExecuteResult : ReturningRow[]>;
    /**
     * Execute a standalone `SqlFragment` on this handle and return its rows.
     * Mutation fragments (`INSERT`/`UPDATE`/`DELETE`/… including after
     * `WITH`) reject with `INVALID_PARAM` instead of silently discarding
     * `rowsAffected` (DB-14) — use `execute()` for writes.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on invalid query, closed handle, mutation fragment, or database error.
     * @since 0.0.0-alpha.2
     */
    run<Row = DbRow>(
      fragment: SqlFragment,
      options?: DbQueryOptions,
    ): Promise<Row[]>;

    /**
     * Execute a raw SQL statement with positional (`?`) or named (`@name`) parameters.
     *
     * @throws {TypeError} when `sql` is not a string, `SqlFragment`, or mutation builder.
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.execute("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
     * const res = await db.execute("INSERT INTO users (name) VALUES (?)", ["Ada"]);
     * console.log(res.rowsAffected);
     * ```
     * @example
     * ```ts
     * import { openSqlite, sql } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const res = await db.execute(sql`DELETE FROM users WHERE name = ${"Ada"}`);
     * console.log(res.rowsAffected);
     * ```
     * @since 0.0.0-alpha.0
     */
    execute(sql: string, params?: DbParams, options?: DbQueryOptions): Promise<DbExecuteResult>;
    /**
     * Execute a `SqlFragment` or mutation builder without returning rows.
     *
     * @throws {TypeError} when `sql` is not a string, `SqlFragment`, or mutation builder.
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, or database error.
     * @since 0.0.0-alpha.2
     */
    execute(
      query: SqlFragment | AnyMutationBuilder<unknown>,
      options?: DbQueryOptions,
    ): Promise<DbExecuteResult>;

    /**
     * Query a bounded batch of rows as plain objects keyed by column name.
     *
     * Bounded by `RowLimit::default()` (1,000 rows, 1 MiB) unless overridden
     * via `options`. Signed 64-bit integer columns (`i64`) return `number`
     * within `[Number.MIN_SAFE_INTEGER, Number.MAX_SAFE_INTEGER]` and `bigint`
     * outside it.
     *
     * @throws {TypeError} when `query` is not a string, `SqlFragment`, or query builder.
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.query("SELECT id, name FROM users WHERE role = ?", ["admin"], {
     *   maxRows: 100,
     * });
     * console.log(rows);
     * ```
     * @example
     * ```ts
     * import { openSqlite, select } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const rows = await db.query(select("users").select("id", "name").limit(10));
     * console.log(rows);
     * ```
     * @since 0.0.0-alpha.0
     */
    query(sql: string, params?: DbParams, options?: DbQueryOptions): Promise<DbRow[]>;
    /**
     * Execute a `SqlFragment`, `SelectBuilder`, or `RETURNING` mutation builder
     * and return all matching rows.
     *
     * @throws {TypeError} when `query` is not a string, `SqlFragment`, or query builder.
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) on closed handle, invalid SQL/params, limit exceeded, or database error.
     * @since 0.0.0-alpha.2
     */
    query<Row = DbRow>(
      query: SqlFragment | AnySelectBuilder<Row> | AnyMutationBuilder<Row>,
      options?: DbQueryOptions,
    ): Promise<Row[]>;

    /**
     * Query at most one row, or `null` when no row matched.
     * Rejects with `code === "CARDINALITY"` if more than one row matched.
     *
     * @throws {TypeError} when `query` is not a string, `SqlFragment`, or query builder.
     * @throws {DbError} (`"CARDINALITY"`, `"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) if more than 1 row matches or on query failure.
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.queryOne("SELECT id, name FROM users WHERE id = ?", [1]);
     * console.log(user);
     * ```
     * @example
     * ```ts
     * import { openSqlite, sql } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const user = await db.queryOne<{ id: number }>(sql`SELECT id FROM users WHERE email = ${"ada@example.com"}`);
     * console.log(user?.id);
     * ```
     * @since 0.0.0-alpha.0
     */
    queryOne(sql: string, params?: DbParams, options?: DbQueryOptions): Promise<DbRow | null>;
    /**
     * Execute a `SqlFragment`, `SelectBuilder`, or `RETURNING` mutation builder
     * and return at most one row (`null` if none, `CARDINALITY` if >1).
     *
     * @throws {TypeError} when `query` is not a string, `SqlFragment`, or query builder.
     * @throws {DbError} (`"CARDINALITY"`, `"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"PARAMETER"`, `"DATABASE"`) if more than 1 row matches or on query failure.
     * @since 0.0.0-alpha.2
     */
    queryOne<Row = DbRow>(
      query: SqlFragment | AnySelectBuilder<Row> | AnyMutationBuilder<Row>,
      options?: DbQueryOptions,
    ): Promise<Row | null>;

    /**
     * Close a pool handle and wait for worker cleanup (idempotent).
     * On a `Transaction`, calling `close()` directly throws `DbError` (`code === "SQL"`).
     *
     * Prefer explicit `close()`/`await using` (DB-05): a handle that becomes
     * unreachable without closing is reclaimed by a `FinalizationRegistry`
     * fallback where the engine exposes one, but GC timing is not a cleanup
     * contract — each `:memory:` pool owns a native worker thread until
     * closed or finalized.
     *
     * @throws {DbError} (`"SQL"`) when called directly on a `Transaction` handle (idempotent on `Database`).
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * const db = await openSqlite(":memory:");
     * try {
     *   console.log(db.dialect);
     * } finally {
     *   await db.close();
     * }
     * ```
     * @since 0.0.0-alpha.0
     */
    close(): Promise<void>;

    /**
     * Async disposal hook (`await using`). Closes a `Database` pool; on a
     * `Transaction` handle, resolves cleanly as a no-op because the enclosing
     * `transaction()` / `savepoint()` owns commit and rollback.
     *
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
     * ```
     * @since 0.0.0-alpha.0
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Active single-connection database transaction with nested savepoint support.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Transaction<DB = DbSchema> extends DatabaseHandle<DB> {
    /**
     * Execute `fn` inside a named SQL savepoint (`SAVEPOINT` -> `RELEASE` on
     * resolve, `ROLLBACK TO` + `RELEASE` on reject).
     *
     * Concurrent overlapping `savepoint()` calls on the same handle reject with
     * `DbError` (`code === "SQL"`); use nested `sp.savepoint(...)` on the child
     * handle or await sequential calls instead.
     *
     * @throws {DbError} (`"CLOSED"`, `"INVALID_PARAM"`, `"SQL"`, `"DATABASE"`) on invalid name, overlapping savepoint, max nesting depth (64), or SQL failure (and rethrows callback errors).
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.transaction(async (tx) => {
     *   await tx.insertInto("users").values({ name: "Ada" }).execute();
     *   await tx.savepoint("optional_step", async (sp) => {
     *     await sp.insertInto("audit").values({ msg: "ok" }).execute();
     *   });
     * });
     * ```
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.transaction(async (tx) => {
     *   await tx.insertInto("users").values({ name: "Ada" }).execute();
     *   await tx.savepoint("nested_outer", async (sp1) => {
     *     await sp1.savepoint("nested_inner", async (sp2) => {
     *       await sp2.execute("INSERT INTO logs (msg) VALUES (?)", ["inner"]);
     *     });
     *   }).catch(() => {});
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    savepoint<R>(name: string, fn: (sp: Transaction<DB>) => Promise<R> | R): Promise<R>;

    /**
     * Nested `transaction()` calls on an active transaction handle always
     * reject with `DbError` (`code === "SQL"`); use `savepoint()` instead.
     *
     * @throws {DbError} (`"SQL"`) always on an active `Transaction` handle (use `savepoint()` instead).
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.transaction(async (tx) => {
     *   await tx.savepoint("inner", async (sp) => {
     *     await sp.execute("SELECT 1");
     *   });
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    transaction<R>(fn: (tx: Transaction<DB>) => Promise<R> | R): Promise<R>;
  }

  /**
   * Handle to an open database pool.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Database<DB = DbSchema> extends DatabaseHandle<DB> {
    /**
     * Opaque brand present only on genuine `Database` handles returned by
     * `open()`/`openSqlite()` (type-level only; never constructed by user
     * code). It makes `vael:db/migrate`'s `MigrationDatabase`/
     * `MigrationTarget` reject hand-written structural
     * `{ dialect, close }` lookalikes at compile time while accepting any
     * `Database<Schema>`.
     *
     * @since 0.0.0-alpha.22
     */
    readonly __vaelDatabaseBrand: true;

    /**
     * Execute `fn` inside a database transaction (`COMMIT` on resolve, `ROLLBACK` on reject).
     *
     * Inside the callback use only the `tx` handle (DB-06): on a
     * single-connection pool (`max_connections: 1`, always for `:memory:`)
     * the transaction holds the pool's only session, so pool-level calls on
     * the outer `Database` handle — including a nested `transaction()` —
     * reject immediately with `reason: "ReentrantPoolAccess"` instead of
     * deadlocking; await the transaction promise before reusing the handle
     * (overlapping `transaction()` calls on such a pool likewise reject —
     * serialize them). Driver-specific recovery: on SQLite, statement-local
     * errors caught inside the callback (constraint violations, invalid
     * SQL, busy, overflow) do not abort the transaction (DB-07) -- the
     * failed statement rolls back alone (per-statement savepoint) and
     * earlier work commits. On PostgreSQL (and other providers) a failed
     * statement aborts the whole transaction: subsequent statements fail
     * until rollback, unless the statement ran inside `tx.savepoint()`,
     * whose rollback restores the transaction to a usable state. Only
     * unrecoverable failures (lost connection, unknown write outcome,
     * failed savepoint rollback/release) poison the transaction
     * (`reason: "TransactionPoisoned"`); `tx.savepoint()` is the recoverable
     * unit when you need partial rollback of caught errors on any driver.
     * Committing while child savepoints are still active is rejected
     * (`reason: "SavepointsPending"`) instead of racing savepoint cleanup.
     *
     * @throws {DbError} (`"CLOSED"`, `"SQL"`, `"DATABASE"`) on closed handle or transaction failure (and rethrows callback errors after `ROLLBACK`).
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * const userId = await db.transaction(async (tx) => {
     *   const row = await tx.insertInto("users").values({ name: "Ada" }).returning("id").one();
     *   await tx.insertInto("profiles").values({ user_id: row.id }).execute();
     *   return row.id;
     * });
     * console.log(userId);
     * ```
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     *
     * await using db = await openSqlite(":memory:");
     * await db.transaction(async (tx) => {
     *   await tx.sql`UPDATE accounts SET balance = balance - ${100} WHERE id = ${1}`.execute();
     *   await tx.sql`UPDATE accounts SET balance = balance + ${100} WHERE id = ${2}`.execute();
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    transaction<R>(fn: (tx: Transaction<DB>) => Promise<R> | R): Promise<R>;
  }

  /**
   * Safe SQL tagged template and parameter/identifier helpers.
   *
   * @since 0.0.0-alpha.2
   */
  export const sql: SqlTag;

  /**
   * Construct a schema-qualified or aliased table reference.
   *
   * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
   * @example
   * ```ts
   * import { select, table } from "vael:db";
   *
   * const q = select(table("users", { schema: "public", as: "u" })).select("id", "email");
   * console.log(q.toSql("postgres"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function table<Name extends string, Alias extends string = Name>(
    name: Name,
    opts?: { readonly schema?: string; readonly as?: Alias },
  ): DbTableRef<Name, Alias>;

  /**
   * Construct an explicit SQL column reference (`col("id")` or `col("u", "id")`).
   *
   * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
   * @example
   * ```ts
   * import { col, select } from "vael:db";
   *
   * const q = select("users").join("orders", col("users", "id"), col("orders", "user_id"));
   * console.log(q.toSql("sqlite"));
   * ```
   * @example
   * ```ts
   * import { col, select } from "vael:db";
   *
   * const q = select("users").where(col("active"), "=", true);
   * console.log(q.toSql("sqlite"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function col<T extends string, C extends string>(table: T, column: C): DbColumnRef<T, C>;
  export function col<C extends string>(column: C): DbColumnRef<string, C>;

  /**
   * Construct a validated SQL function call expression (`func("COUNT", "*")`).
   *
   * @since 0.0.0-alpha.2
   */
  export const func: {
    /**
     * Construct a validated SQL function call expression (`name(...args)`).
     *
     * @example
     * ```ts
     * import { col, func, select } from "vael:db";
     *
     * const q = select("users").select({
     *   total: func<number>("COUNT", "*"),
     *   firstEmail: func<string>("MIN", col("email")),
     * });
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    <V = unknown>(name: string, ...args: readonly unknown[]): DbExpr<V>;
    /**
     * Construct a validated SQL aggregate call with `DISTINCT` (`name(DISTINCT ...args)`).
     *
     * @example
     * ```ts
     * import { col, func, select } from "vael:db";
     *
     * const q = select("orders").select({
     *   uniqueBuyers: func.distinct<number>("COUNT", col("user_id")),
     * });
     * console.log(q.toSql("sqlite"));
     * ```
     * @since 0.0.0-alpha.2
     */
    distinct<V = unknown>(name: string, ...args: readonly unknown[]): DbExpr<V>;
  };

  /**
   * Construct an unbound `SELECT` query builder.
   *
   * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
   * @example
   * ```ts
   * import { openSqlite, select } from "vael:db";
   *
   * await using db = await openSqlite(":memory:");
   * const q = select("users").select("id", "name").where("active", true);
   * const rows = await db.run(q);
   * console.log(rows);
   * ```
   * @example
   * ```ts
   * import { select } from "vael:db";
   *
   * const cte = select("orders").select("user_id").where("paid", true);
   * const q = select().with("paid_orders", cte).from("paid_orders").select("user_id");
   * console.log(q.toSql("postgres"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function select<DB = DbSchema>(): SelectBuilder<DB, string, DbRow, DbRow>;
  export function select<
    DB = DbSchema,
    T extends (keyof DB & string) | (string & {}) | DbTableRef = string,
  >(table: T): SelectBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>, ResolveTableRow<DB, T>>;

  /**
   * Construct an unbound `INSERT INTO` query builder.
   *
   * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
   * @example
   * ```ts
   * import { insertInto, openSqlite } from "vael:db";
   *
   * await using db = await openSqlite(":memory:");
   * const q = insertInto("users").values({ name: "Ada" });
   * const res = await db.run(q);
   * console.log(res.rowsAffected);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function insertInto<
    DB = DbSchema,
    T extends (keyof DB & string) | DbTableRef = keyof DB & string,
  >(table: T): InsertBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>>;

  /**
   * Construct an unbound `UPDATE` query builder.
   *
   * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
   * @example
   * ```ts
   * import { openSqlite, update } from "vael:db";
   *
   * await using db = await openSqlite(":memory:");
   * const q = update("users").set("active", false).where("id", 1);
   * const res = await db.run(q);
   * console.log(res.rowsAffected);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function update<
    DB = DbSchema,
    T extends (keyof DB & string) | DbTableRef = keyof DB & string,
  >(table: T): UpdateBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>>;

  /**
   * Construct an unbound `DELETE FROM` query builder.
   *
   * @throws {DbError} (`"INVALID_PARAM"`) on invalid identifier, table reference, or argument type.
   * @example
   * ```ts
   * import { deleteFrom, openSqlite } from "vael:db";
   *
   * await using db = await openSqlite(":memory:");
   * const q = deleteFrom("sessions").where("expired", true);
   * const res = await db.run(q);
   * console.log(res.rowsAffected);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function deleteFrom<
    DB = DbSchema,
    T extends (keyof DB & string) | DbTableRef = keyof DB & string,
  >(table: T): DeleteBuilder<DB, TableNameOf<T>, ResolveTableRow<DB, T>>;

  /**
   * Open a database from a strict configuration object or JSON configuration string.
   *
   * A `string` argument here is always JSON, never a DSN (DB-13): DSN
   * strings are accepted only as `vael:db/migrate` targets. Passing one
   * (for example `"sqlite::memory:"`) rejects with `CONFIG` saying so —
   * use `openSqlite(path)` / `openSqlite(":memory:")` for SQLite files.
   *
   * @throws {DbError} (`"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"DATABASE"`) on invalid configuration, disabled driver feature, or connection failure.
   * @example
   * ```ts
   * import { open } from "vael:db";
   *
   * await using db = await open({
   *   driver: "sqlite",
   *   database: "./app.db",
   *   busy_timeout_ms: 5_000,
   * });
   * console.log(db.dialect);
   * ```
   * @example
   * ```ts
   * import { open } from "vael:db";
   *
   * type AppSchema = { users: { id: number; email: string } };
   * await using db = await open<AppSchema>({
   *   driver: "postgres",
   *   host: "127.0.0.1",
   *   port: 5432,
   *   database: "app",
   *   user: "app_user",
   *   password: "secret",
   *   tlsMode: "verifyFull",
   * });
   * const users = await db.from("users").select("id", "email").all();
   * console.log(users);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function open<DB = DbSchema>(
    config: DbConfig | string,
  ): Promise<Database<DB>>;

  /**
   * Open a database from a vanilla-JS custom provider, either by
   * registered driver name or with an inline `provider`.
   *
   * The returned handle is a genuine `Database` with the identical
   * surface as a native handle (`dialect`, `close()`, `[Symbol.asyncDispose]`,
   * `from()`, `insertInto()`, `update()`, `deleteFrom()`, `sql` templates,
   * `query()`/`queryOne()`/`execute()`/`run()`, `transaction()`, `stream()`,
   * and builder `.options(...)`), compiled for the provider's dialect by
   * the shared Rust compiler. The same handle (or this config object) is
   * accepted directly by every `vael:db/migrate` operation.
   *
   * @throws {DbError} (`"CONFIG"`, `"DATABASE"`) on an unregistered driver
   *   name, an invalid `options` object, an invalid provider connection,
   *   or a provider `open()` failure.
   * @example
   * ```ts
   * import { defineDbProvider, open, registerDbProvider } from "vael:db";
   *
   * const turso = defineDbProvider<{ url: string; authToken: string }>({
   *   name: "turso",
   *   dialect: "sqlite",
   *   open: async (config) => ({
   *     query: (sqlText, params) => tursoQuery(config.options, sqlText, params),
   *     execute: (sqlText, params) => tursoExecute(config.options, sqlText, params),
   *   }),
   * });
   * registerDbProvider(turso);
   * await using byName = await open({ driver: "turso", options: { url: "libsql://x", authToken: "t" } });
   * await using inline = await open({ provider: turso, options: { url: "libsql://x", authToken: "t" } });
   * const user = await byName.sql`SELECT * FROM users WHERE id = ${1}`.first();
   * ```
   * @since 0.0.0-alpha.24
   */
  export function open<DB = DbSchema, TOptions = Record<string, unknown>>(
    config: CustomDbConfig<TOptions>,
  ): Promise<Database<DB>>;

  /**
   * Define a vanilla-JS custom database provider and return its branded,
   * frozen `DbProvider` handle.
   *
   * The spec must be a plain non-Proxy object with a lowercase slug
   * `name` (`[a-z][a-z0-9._-]{0,63}`) that does not collide with a
   * built-in driver name (`"sqlite"`, `"postgres"`, `"mysql"`,
   * `"mariadb"`, `"mssql"`), an optional `dialect` (default `"sqlite"`),
   * and an `open(config)` factory. Defining a provider does not register
   * it globally; pass it inline via `open({ provider })` or register it
   * with `registerDbProvider()`.
   *
   * @throws {DbError} (`"CONFIG"`) on an invalid spec, name, dialect, or
   *   a built-in driver name collision.
   * @example
   * ```ts
   * import { defineDbProvider } from "vael:db";
   *
   * const d1 = defineDbProvider({
   *   name: "cloudflare-d1",
   *   dialect: "sqlite",
   *   open: async (config) => ({
   *     query: (sqlText, params) => d1Query(config.options, sqlText, params),
   *     execute: (sqlText, params) => d1Execute(config.options, sqlText, params),
   *   }),
   * });
   * ```
   * @since 0.0.0-alpha.24
   */
  export function defineDbProvider<TOptions = Record<string, unknown>>(
    spec: DbProviderSpec<TOptions>,
  ): DbProvider<TOptions>;

  /**
   * Register a custom provider (branded handle or plain spec) under its
   * `name` so it can be opened by driver name:
   * `open({ driver: "turso", options: { ... } })`.
   *
   * The registry is bounded to 64 providers. Registering a duplicate
   * name rejects unless `{ replace: true }` is passed. Built-in driver
   * names can never be registered.
   *
   * @throws {DbError} (`"CONFIG"`) on an invalid provider, a duplicate
   *   name without `replace`, or a full registry.
   * @example
   * ```ts
   * import { defineDbProvider, open, registerDbProvider } from "vael:db";
   *
   * const turso = defineDbProvider({ name: "turso", open: async () => tursoConn() });
   * registerDbProvider(turso);
   * await using db = await open({ driver: "turso", options: { url: "libsql://x" } });
   * ```
   * @since 0.0.0-alpha.24
   */
  export function registerDbProvider<TOptions = Record<string, unknown>>(
    provider: DbProvider<TOptions> | DbProviderSpec<TOptions>,
    opts?: { readonly replace?: boolean },
  ): DbProvider<TOptions>;

  /**
   * Remove a registered custom provider by name.
   *
   * @returns `true` when a provider was removed, `false` otherwise.
   * @example
   * ```ts
   * import { unregisterDbProvider } from "vael:db";
   *
   * console.log(unregisterDbProvider("turso"));
   * ```
   * @since 0.0.0-alpha.24
   */
  export function unregisterDbProvider(name: string): boolean;

  /**
   * Return a frozen snapshot of the registered custom provider names,
   * in registration order.
   *
   * @example
   * ```ts
   * import { listDbProviders } from "vael:db";
   *
   * console.log(listDbProviders());
   * ```
   * @since 0.0.0-alpha.24
   */
  export function listDbProviders(): readonly string[];

  /**
   * Open a SQLite database (defaults to `":memory:"`).
   *
   * @throws {DbError} (`"CONFIG"`, `"DATABASE"`) on invalid path/config or SQLite open failure.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   *
   * await using db = await openSqlite();
   * await db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL)");
   * ```
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   *
   * type Schema = { users: { id: number; name: string } };
   * await using db = await openSqlite<Schema>("./data/app.db");
   * const users = await db.from("users").select("id", "name").all();
   * console.log(users);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function openSqlite<DB = DbSchema>(
    database?: string,
  ): Promise<Database<DB>>;
}
