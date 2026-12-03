/**
 * Zero-ORM fluent SQL query builder, safe tagged templates, savepoints, rich
 * SQL types, and strict JSON configuration for `vael:db`.
 *
 * Available in the `vjs` (`vaeljs`) runtime only; absent in `vjs-lite`.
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
     * Optional underlying provider error category (for example `"Overflow"`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly databaseKind?: string;

    /**
     * Optional static invalid-argument reason (for example `"MissingWhereClause"`).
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
    /** Whether to enable fail-closed TLS verification for the connection (defaults to `false`). @since 0.0.0-alpha.0 */
    tls?: boolean;
    /** Explicit transport security mode (`"verifyFull" | "insecure" | "plaintext"`). @since 0.0.0-alpha.2 */
    tlsMode?: "verifyFull" | "insecure" | "plaintext";
    /** Explicit PEM CA certificate bundle path for `"verifyFull"` TLS mode. @since 0.0.0-alpha.2 */
    caFile?: string;
    /** Maximum connection pool size (`1..=1024`, defaults to `5`). @since 0.0.0-alpha.2 */
    max_connections?: number;
    /** Connect/acquire timeout in milliseconds (`1..=300000`, defaults to `15000`). @since 0.0.0-alpha.2 */
    connect_timeout_ms?: number;
  }

  /**
   * Strict JSON configuration accepted by `open(config)`.
   *
   * @since 0.0.0-alpha.0
   */
  export type DbConfig = SqliteDbConfig | NetworkDbConfig;

  /**
   * Typed SQL parameter wrapper created by `sql.uuid`, `sql.date`, `sql.timestamp`,
   * `sql.timestampTz`, `sql.decimal`, or `sql.json`.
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
   * @since 0.0.0-alpha.2
   */
  export interface DbQueryOptions {
    /** Per-query deadline in milliseconds (`1..=300000`). @since 0.0.0-alpha.2 */
    readonly timeoutMs?: number;
    /** Maximum result rows (`1..=100000`, defaults to `1000`). @since 0.0.0-alpha.2 */
    readonly maxRows?: number;
    /** Maximum aggregate result bytes (`1..=33554432`, defaults to `1048576`). @since 0.0.0-alpha.2 */
    readonly maxBytes?: number;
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
    readonly name: Name;
    readonly schema?: string;
    readonly as?: Alias;
  }

  /**
   * Explicit SQL column or identifier reference (`col(...)` / `sql.ident(...)`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbColumnRef<T extends string = string, C extends string = string> {
    readonly __vaelDbKind: "column";
    readonly table?: T;
    readonly column: C;
  }

  /**
   * Composable AST expression node built by `ExprBuilder` or `func()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DbExpr<V = unknown> {
    readonly __vaelDbKind: "expr";
    readonly __type?: V;
  }

  /**
   * Parameterized SQL fragment returned by the `sql` tagged template or `sql.raw` / `sql.join`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SqlFragment {
    readonly __vaelDbKind: "sql_fragment";
    readonly sql: string;
    readonly params: readonly DbParamValue[];
    toSql(dialect: DbDialect): RenderedSql;
  }

  /**
   * Dialect-specific rendered SQL text paired with its ordered bound parameters.
   *
   * @since 0.0.0-alpha.2
   */
  export interface RenderedSql {
    readonly sql: string;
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
   * Expression builder passed to `.where((eb) => ...)`, `.orWhere(...)`,
   * `.having(...)`, and `.join(table, (eb) => ...)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ExprBuilder<Row extends DbRow = DbRow> {
    col<K extends keyof Row & string>(column: K): DbExpr<Row[K]>;
    col(table: string, column: string): DbExpr<unknown>;
    lit<V extends DbParamValue>(value: V): DbExpr<V>;
    val<V extends DbParamValue>(value: V): DbExpr<V>;
    null(): DbExpr<null>;
    excluded(column: string): DbExpr<unknown>;
    eq<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    eq(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    ne<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    ne(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    lt<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    lt(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    lte<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    lte(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    le(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    gt<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    gt(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    gte<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): DbExpr<boolean>;
    gte(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    ge(
      lhs: DbExpr<unknown> | DbColumnRef | SqlFragment | string,
      rhs: DbExpr<unknown> | DbColumnRef | SqlFragment | DbParamValue,
    ): DbExpr<boolean>;
    like<K extends keyof Row & string>(column: K, pattern: string | DbExpr<string>): DbExpr<boolean>;
    like(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    notLike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    iLike<K extends keyof Row & string>(column: K, pattern: string | DbExpr<string>): DbExpr<boolean>;
    iLike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    ilike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    notILike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    notIlike(lhs: DbExpr<unknown> | DbColumnRef | string, pattern: string | DbExpr<string>): DbExpr<boolean>;
    inList<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DbSchema, string, DbRow>,
    ): DbExpr<boolean>;
    inList(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | SelectBuilder<DbSchema, string, DbRow>,
    ): DbExpr<boolean>;
    in(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | SelectBuilder<DbSchema, string, DbRow>,
    ): DbExpr<boolean>;
    notInList<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DbSchema, string, DbRow>,
    ): DbExpr<boolean>;
    notInList(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | SelectBuilder<DbSchema, string, DbRow>,
    ): DbExpr<boolean>;
    notIn(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      values: readonly DbParamValue[] | SelectBuilder<DbSchema, string, DbRow>,
    ): DbExpr<boolean>;
    isNull(column: (keyof Row & string) | DbExpr<unknown> | DbColumnRef): DbExpr<boolean>;
    isNotNull(column: (keyof Row & string) | DbExpr<unknown> | DbColumnRef): DbExpr<boolean>;
    between<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbExpr<Row[K]> | DbTypedParam,
      high: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): DbExpr<boolean>;
    between(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): DbExpr<boolean>;
    notBetween(
      lhs: DbExpr<unknown> | DbColumnRef | string,
      low: DbParamValue | DbExpr<unknown>,
      high: DbParamValue | DbExpr<unknown>,
    ): DbExpr<boolean>;
    and(...predicates: readonly (DbExpr<boolean> | SqlFragment)[]): DbExpr<boolean>;
    or(...predicates: readonly (DbExpr<boolean> | SqlFragment)[]): DbExpr<boolean>;
    not(predicate: DbExpr<boolean> | SqlFragment): DbExpr<boolean>;
    add(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    sub(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    mul(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    div(lhs: DbExpr<unknown> | DbColumnRef | DbParamValue, rhs: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    neg(expr: DbExpr<unknown> | DbColumnRef | DbParamValue): DbExpr<number>;
    func<V = unknown>(name: string, ...args: readonly unknown[]): DbExpr<V>;
    countAll(): DbExpr<number | bigint>;
    count(expr?: unknown): DbExpr<number | bigint>;
    sum(expr: unknown): DbExpr<number | bigint | string | null>;
    avg(expr: unknown): DbExpr<number | null>;
    min<V = unknown>(expr: unknown): DbExpr<V | null>;
    max<V = unknown>(expr: unknown): DbExpr<V | null>;
    coalesce<V = unknown>(...args: readonly unknown[]): DbExpr<V>;
    caseWhen<V = unknown>(
      arms: readonly (readonly [DbExpr<boolean> | SqlFragment, unknown] | { readonly when: DbExpr<boolean> | SqlFragment; readonly then: unknown })[],
      elseExpr?: unknown,
    ): DbExpr<V>;
    exists(subquery: SelectBuilder<DbSchema, string, DbRow>): DbExpr<boolean>;
    subquery<V = unknown>(subquery: SelectBuilder<DbSchema, string, DbRow>): DbExpr<V>;
    raw(fragment: SqlFragment | string, params?: readonly DbParamValue[]): DbExpr<unknown>;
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

  type TableRow<DB extends DbSchema, T> = TableNameOf<T> extends keyof DB
    ? DB[TableNameOf<T>]
    : DbRow;

  /**
   * Immutable fluent `SELECT` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SelectBuilder<
    DB extends DbSchema = DbSchema,
    T extends string = string,
    Row extends DbRow = DbRow,
  > {
    from<NextT extends (keyof DB & string) | DbTableRef>(
      table: NextT,
    ): SelectBuilder<DB, TableNameOf<NextT>, TableRow<DB, NextT>>;
    with(name: string, cte: SelectBuilder<DB, string, DbRow>): SelectBuilder<DB, T, Row>;
    withRecursive(name: string, cte: SelectBuilder<DB, string, DbRow>): SelectBuilder<DB, T, Row>;
    distinct(): SelectBuilder<DB, T, Row>;
    select<K extends keyof Row & string>(...columns: readonly K[]): SelectBuilder<DB, T, Pick<Row, K>>;
    select<K extends keyof Row & string>(columns: readonly K[]): SelectBuilder<DB, T, Pick<Row, K>>;
    select<M extends Record<string, (keyof Row & string) | DbExpr | DbColumnRef | SqlFragment>>(
      projection: M,
    ): SelectBuilder<
      DB,
      T,
      { [P in keyof M]: M[P] extends keyof Row ? Row[M[P]] : M[P] extends DbExpr<infer V> ? V : unknown }
    >;
    select(...items: readonly ((keyof Row & string) | DbExpr | DbColumnRef | SqlFragment)[]): SelectBuilder<DB, T, DbRow>;
    selectAll(): SelectBuilder<DB, T, Row>;
    selectTableAll(table: string): SelectBuilder<DB, T, DbRow>;
    where<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): SelectBuilder<DB, T, Row>;
    where<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): SelectBuilder<DB, T, Row>;
    where(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): SelectBuilder<DB, T, Row>;
    where(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, Row>;
    where(predicate: DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, Row>;
    where(
      lhs: DbColumnRef | DbExpr<unknown>,
      opOrVal: CompareOp | DbParamValue | DbExpr<unknown> | DbColumnRef,
      maybeVal?: DbParamValue | DbExpr<unknown> | DbColumnRef,
    ): SelectBuilder<DB, T, Row>;
    orWhere<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): SelectBuilder<DB, T, Row>;
    orWhere<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbColumnRef | DbTypedParam,
    ): SelectBuilder<DB, T, Row>;
    orWhere(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): SelectBuilder<DB, T, Row>;
    orWhere(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, Row>;
    orWhere(predicate: DbExpr<boolean> | SqlFragment): SelectBuilder<DB, T, Row>;
    whereIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DB, string, DbRow>,
    ): SelectBuilder<DB, T, Row>;
    whereIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | SelectBuilder<DB, string, DbRow>,
    ): SelectBuilder<DB, T, Row>;
    whereNotIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DB, string, DbRow>,
    ): SelectBuilder<DB, T, Row>;
    whereNotIn(
      column: DbColumnRef | DbExpr<unknown>,
      values: readonly DbParamValue[] | SelectBuilder<DB, string, DbRow>,
    ): SelectBuilder<DB, T, Row>;
    whereNull(column: (keyof Row & string) | DbColumnRef | DbExpr<unknown>): SelectBuilder<DB, T, Row>;
    whereNotNull(column: (keyof Row & string) | DbColumnRef | DbExpr<unknown>): SelectBuilder<DB, T, Row>;
    whereBetween<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbTypedParam,
      high: Row[K] | DbTypedParam,
    ): SelectBuilder<DB, T, Row>;
    whereBetween(
      column: DbColumnRef | DbExpr<unknown>,
      low: DbParamValue,
      high: DbParamValue,
    ): SelectBuilder<DB, T, Row>;
    whereNotBetween<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbTypedParam,
      high: Row[K] | DbTypedParam,
    ): SelectBuilder<DB, T, Row>;
    whereLike<K extends keyof Row & string>(column: K, pattern: string): SelectBuilder<DB, T, Row>;
    whereLike(column: DbColumnRef | DbExpr<unknown>, pattern: string): SelectBuilder<DB, T, Row>;
    whereILike<K extends keyof Row & string>(column: K, pattern: string): SelectBuilder<DB, T, Row>;
    whereILike(column: DbColumnRef | DbExpr<unknown>, pattern: string): SelectBuilder<DB, T, Row>;
    whereExists(subquery: SelectBuilder<DbSchema, string, DbRow>): SelectBuilder<DB, T, Row>;
    when<NextRow extends DbRow = Row>(
      condition: unknown,
      apply: (q: SelectBuilder<DB, T, Row>) => SelectBuilder<DB, T, NextRow>,
    ): SelectBuilder<DB, T, NextRow>;
    join(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow>;
    join(
      table: string | DbTableRef,
      lhs: string | DbColumnRef | DbExpr<unknown>,
      rhs: string | DbColumnRef | DbExpr<unknown>,
    ): SelectBuilder<DB, T, DbRow>;
    innerJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow>;
    leftJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow>;
    rightJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow>;
    fullJoin(
      table: string | DbTableRef,
      on: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<DbRow>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, DbRow>;
    crossJoin(table: string | DbTableRef): SelectBuilder<DB, T, DbRow>;
    groupBy(
      ...columns: readonly ((keyof Row & string) | DbExpr | DbColumnRef | SqlFragment)[]
    ): SelectBuilder<DB, T, Row>;
    groupBy(
      columns: readonly ((keyof Row & string) | DbExpr | DbColumnRef | SqlFragment)[],
    ): SelectBuilder<DB, T, Row>;
    having(
      predicate: DbExpr<boolean> | SqlFragment | ((eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment),
    ): SelectBuilder<DB, T, Row>;
    orderBy(
      column: (keyof Row & string) | DbExpr | DbColumnRef | SqlFragment,
      dir?: "asc" | "desc",
      opts?: { readonly nulls?: "first" | "last" },
    ): SelectBuilder<DB, T, Row>;
    orderBy(
      column: (keyof Row & string) | DbExpr | DbColumnRef | SqlFragment,
      opts: { readonly dir?: "asc" | "desc"; readonly nulls?: "first" | "last" },
    ): SelectBuilder<DB, T, Row>;
    orderAsc(column: (keyof Row & string) | DbExpr | DbColumnRef): SelectBuilder<DB, T, Row>;
    orderDesc(column: (keyof Row & string) | DbExpr | DbColumnRef): SelectBuilder<DB, T, Row>;
    limit(count: number): SelectBuilder<DB, T, Row>;
    offset(count: number): SelectBuilder<DB, T, Row>;
    page(limit: number, offset: number): SelectBuilder<DB, T, Row>;
    forUpdate(mode?: "update" | "skipLocked" | "nowait"): SelectBuilder<DB, T, Row>;
    forShare(): SelectBuilder<DB, T, Row>;
    union(other: SelectBuilder<DB, string, DbRow>): SelectBuilder<DB, T, Row>;
    unionAll(other: SelectBuilder<DB, string, DbRow>): SelectBuilder<DB, T, Row>;
    intersect(other: SelectBuilder<DB, string, DbRow>): SelectBuilder<DB, T, Row>;
    except(other: SelectBuilder<DB, string, DbRow>): SelectBuilder<DB, T, Row>;
    options(opts: DbQueryOptions): SelectBuilder<DB, T, Row>;
    toSql(dialect?: DbDialect): RenderedSql;
    all(): Promise<Row[]>;
    first(): Promise<Row | null>;
    one(): Promise<Row>;
    value<K extends keyof Row & string>(column: K): Promise<Row[K] | null>;
    value(column: DbColumnRef): Promise<unknown>;
    pluck<K extends keyof Row & string>(column: K): Promise<Row[K][]>;
    pluck(column: DbColumnRef): Promise<unknown[]>;
    exists(): Promise<boolean>;
    count(): Promise<number | bigint>;
  }

  /**
   * Immutable fluent `INSERT` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export interface InsertBuilder<
    DB extends DbSchema = DbSchema,
    T extends string = string,
    Row extends DbRow = T extends keyof DB ? DB[T] : DbRow,
    ReturningRow extends DbRow = never,
  > {
    values(
      rowOrRows:
        | Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbTypedParam<Row[K]> | undefined }>
        | readonly Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbTypedParam<Row[K]> | undefined }>[],
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    upsert(
      conflictTarget: readonly (keyof Row & string)[],
      updateColumns: readonly (keyof Row & string)[],
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    onConflict(
      conflictTarget: readonly (keyof Row & string)[],
      config:
        | { readonly action: "ignore" }
        | {
            readonly action: "update";
            readonly columns?: readonly (keyof Row & string)[];
            readonly set?: Partial<Row> | Record<string, DbExpr | DbParamValue>;
          },
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    insertIgnore(): InsertBuilder<DB, T, Row, ReturningRow>;
    onDuplicateKeyUpdate(
      assignments: readonly (keyof Row & string)[] | Partial<Row> | Record<string, DbExpr | DbParamValue>,
    ): InsertBuilder<DB, T, Row, ReturningRow>;
    returning<K extends keyof Row & string>(
      ...columns: readonly K[]
    ): InsertBuilder<DB, T, Row, Pick<Row, K>>;
    returning<K extends keyof Row & string>(
      columns: readonly K[],
    ): InsertBuilder<DB, T, Row, Pick<Row, K>>;
    returningAll(): InsertBuilder<DB, T, Row, Row>;
    options(opts: DbQueryOptions): InsertBuilder<DB, T, Row, ReturningRow>;
    toSql(dialect?: DbDialect): RenderedSql;
    execute(): Promise<DbExecuteResult>;
    all(): [ReturningRow] extends [never] ? never : Promise<ReturningRow[]>;
    first(): [ReturningRow] extends [never] ? never : Promise<ReturningRow | null>;
    one(): [ReturningRow] extends [never] ? never : Promise<ReturningRow>;
  }

  /**
   * Immutable fluent `UPDATE` query builder (requires `.where(...)` or `.unfiltered()`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface UpdateBuilder<
    DB extends DbSchema = DbSchema,
    T extends string = string,
    Row extends DbRow = T extends keyof DB ? DB[T] : DbRow,
    ReturningRow extends DbRow = never,
  > {
    set(
      values: Partial<{ [K in keyof Row]: Row[K] | DbExpr<Row[K]> | DbTypedParam<Row[K]> | undefined }>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    set<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam<Row[K]> | undefined,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    where<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    where<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    where(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): UpdateBuilder<DB, T, Row, ReturningRow>;
    where(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    where(predicate: DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    orWhere<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    orWhere<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    orWhere(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DB, string, DbRow>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereNotIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DB, string, DbRow>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereNull(column: (keyof Row & string) | DbColumnRef): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereNotNull(column: (keyof Row & string) | DbColumnRef): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereBetween<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbTypedParam,
      high: Row[K] | DbTypedParam,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereLike<K extends keyof Row & string>(column: K, pattern: string): UpdateBuilder<DB, T, Row, ReturningRow>;
    whereILike<K extends keyof Row & string>(column: K, pattern: string): UpdateBuilder<DB, T, Row, ReturningRow>;
    when(
      condition: unknown,
      apply: (q: UpdateBuilder<DB, T, Row, ReturningRow>) => UpdateBuilder<DB, T, Row, ReturningRow>,
    ): UpdateBuilder<DB, T, Row, ReturningRow>;
    unfiltered(): UpdateBuilder<DB, T, Row, ReturningRow>;
    returning<K extends keyof Row & string>(
      ...columns: readonly K[]
    ): UpdateBuilder<DB, T, Row, Pick<Row, K>>;
    returning<K extends keyof Row & string>(
      columns: readonly K[],
    ): UpdateBuilder<DB, T, Row, Pick<Row, K>>;
    returningAll(): UpdateBuilder<DB, T, Row, Row>;
    options(opts: DbQueryOptions): UpdateBuilder<DB, T, Row, ReturningRow>;
    toSql(dialect?: DbDialect): RenderedSql;
    execute(): Promise<DbExecuteResult>;
    all(): [ReturningRow] extends [never] ? never : Promise<ReturningRow[]>;
    first(): [ReturningRow] extends [never] ? never : Promise<ReturningRow | null>;
    one(): [ReturningRow] extends [never] ? never : Promise<ReturningRow>;
  }

  /**
   * Immutable fluent `DELETE` query builder (requires `.where(...)` or `.unfiltered()`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface DeleteBuilder<
    DB extends DbSchema = DbSchema,
    T extends string = string,
    Row extends DbRow = T extends keyof DB ? DB[T] : DbRow,
    ReturningRow extends DbRow = never,
  > {
    where<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    where<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    where(criteria: Partial<{ [K in keyof Row]: Row[K] | undefined }>): DeleteBuilder<DB, T, Row, ReturningRow>;
    where(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    where(predicate: DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    orWhere<K extends keyof Row & string>(
      column: K,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    orWhere<K extends keyof Row & string>(
      column: K,
      op: CompareOp,
      value: Row[K] | DbExpr<Row[K]> | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    orWhere(fn: (eb: ExprBuilder<Row>) => DbExpr<boolean> | SqlFragment): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DB, string, DbRow>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereNotIn<K extends keyof Row & string>(
      column: K,
      values: readonly (Row[K] | DbTypedParam)[] | SelectBuilder<DB, string, DbRow>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereNull(column: (keyof Row & string) | DbColumnRef): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereNotNull(column: (keyof Row & string) | DbColumnRef): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereBetween<K extends keyof Row & string>(
      column: K,
      low: Row[K] | DbTypedParam,
      high: Row[K] | DbTypedParam,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereLike<K extends keyof Row & string>(column: K, pattern: string): DeleteBuilder<DB, T, Row, ReturningRow>;
    whereILike<K extends keyof Row & string>(column: K, pattern: string): DeleteBuilder<DB, T, Row, ReturningRow>;
    when(
      condition: unknown,
      apply: (q: DeleteBuilder<DB, T, Row, ReturningRow>) => DeleteBuilder<DB, T, Row, ReturningRow>,
    ): DeleteBuilder<DB, T, Row, ReturningRow>;
    unfiltered(): DeleteBuilder<DB, T, Row, ReturningRow>;
    returning<K extends keyof Row & string>(
      ...columns: readonly K[]
    ): DeleteBuilder<DB, T, Row, Pick<Row, K>>;
    returning<K extends keyof Row & string>(
      columns: readonly K[],
    ): DeleteBuilder<DB, T, Row, Pick<Row, K>>;
    returningAll(): DeleteBuilder<DB, T, Row, Row>;
    options(opts: DbQueryOptions): DeleteBuilder<DB, T, Row, ReturningRow>;
    toSql(dialect?: DbDialect): RenderedSql;
    execute(): Promise<DbExecuteResult>;
    all(): [ReturningRow] extends [never] ? never : Promise<ReturningRow[]>;
    first(): [ReturningRow] extends [never] ? never : Promise<ReturningRow | null>;
    one(): [ReturningRow] extends [never] ? never : Promise<ReturningRow>;
  }

  /**
   * Executable tagged-template query runner returned by `db.sql\`...\`` and `tx.sql\`...\``.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BoundSqlRunner<Row extends DbRow = DbRow> {
    options(opts: DbQueryOptions): BoundSqlRunner<Row>;
    toSql(dialect?: DbDialect): RenderedSql;
    execute(): Promise<DbExecuteResult>;
    all(): Promise<Row[]>;
    first(): Promise<Row | null>;
    one(): Promise<Row>;
  }

  /**
   * Safe SQL tagged-template helper and rich-type parameter constructors.
   *
   * @since 0.0.0-alpha.2
   */
  export interface SqlTag {
    (strings: TemplateStringsArray, ...values: readonly unknown[]): SqlFragment;
    ident(name: string): DbColumnRef;
    col(table: string, column: string): DbColumnRef;
    raw(sql: string, params?: readonly DbParamValue[]): SqlFragment;
    join(
      parts: readonly (SqlFragment | DbColumnRef | DbTableRef | DbParamValue)[],
      separator?: string,
    ): SqlFragment;
    uuid(value: string | Uint8Array): DbTypedParam<string>;
    uuid(value: string | Uint8Array | null): DbTypedParam<string | null>;
    date(value: string | Date): DbTypedParam<string>;
    date(value: string | Date | null): DbTypedParam<string | null>;
    timestamp(value: string | Date | bigint): DbTypedParam<string>;
    timestamp(value: string | Date | bigint | null): DbTypedParam<string | null>;
    timestampTz(value: string | Date | bigint): DbTypedParam<string>;
    timestampTz(value: string | Date | bigint | null): DbTypedParam<string | null>;
    decimal(value: string | number | bigint): DbTypedParam<string>;
    decimal(value: string | number | bigint | null): DbTypedParam<string | null>;
    json<T = unknown>(value: T): DbTypedParam<T>;
  }

  /**
   * Shared query-building and execution surface implemented by both
   * `Database<DB>` and `Transaction<DB>`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface DatabaseHandle<DB extends DbSchema = DbSchema> {
    /**
     * Native SQL dialect of this handle (`"sqlite" | "postgres" | "mysql" | "mariadb" | "mssql"`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly dialect: DbDialect;

    /**
     * Start a fluent `SELECT` query against `table`.
     *
     * @since 0.0.0-alpha.2
     */
    from<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): SelectBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

    /**
     * Start a fluent `INSERT INTO` query against `table`.
     *
     * @since 0.0.0-alpha.2
     */
    insertInto<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): InsertBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

    /**
     * Start a fluent `UPDATE` query against `table`.
     *
     * @since 0.0.0-alpha.2
     */
    update<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): UpdateBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

    /**
     * Start a fluent `DELETE FROM` query against `table`.
     *
     * @since 0.0.0-alpha.2
     */
    deleteFrom<T extends (keyof DB & string) | DbTableRef>(
      table: T,
    ): DeleteBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

    /**
     * Build an executable parameterized SQL query from a tagged template.
     *
     * @since 0.0.0-alpha.2
     */
    sql<Row extends DbRow = DbRow>(
      strings: TemplateStringsArray,
      ...values: readonly unknown[]
    ): BoundSqlRunner<Row>;

    /**
     * Execute a standalone unbound query builder or `SqlFragment` on this handle.
     *
     * @since 0.0.0-alpha.2
     */
    run<Row extends DbRow = DbRow>(
      query: SelectBuilder<DB, string, Row>,
      options?: DbQueryOptions,
    ): Promise<Row[]>;
    run<ReturningRow extends DbRow>(
      query:
        | InsertBuilder<DB, string, DbRow, ReturningRow>
        | UpdateBuilder<DB, string, DbRow, ReturningRow>
        | DeleteBuilder<DB, string, DbRow, ReturningRow>,
      options?: DbQueryOptions,
    ): Promise<[ReturningRow] extends [never] ? DbExecuteResult : ReturningRow[]>;
    run<Row extends DbRow = DbRow>(
      fragment: SqlFragment,
      options?: DbQueryOptions,
    ): Promise<Row[]>;

    /**
     * Execute a raw SQL statement, `SqlFragment`, or mutation builder.
     *
     * @since 0.0.0-alpha.0
     */
    execute(sql: string, params?: DbParams, options?: DbQueryOptions): Promise<DbExecuteResult>;
    execute(
      query:
        | SqlFragment
        | InsertBuilder<DB, string, DbRow, DbRow>
        | UpdateBuilder<DB, string, DbRow, DbRow>
        | DeleteBuilder<DB, string, DbRow, DbRow>,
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
     * @since 0.0.0-alpha.0
     */
    query(sql: string, params?: DbParams, options?: DbQueryOptions): Promise<DbRow[]>;
    query<Row extends DbRow = DbRow>(
      query:
        | SqlFragment
        | SelectBuilder<DB, string, Row>
        | InsertBuilder<DB, string, DbRow, Row>
        | UpdateBuilder<DB, string, DbRow, Row>
        | DeleteBuilder<DB, string, DbRow, Row>,
      options?: DbQueryOptions,
    ): Promise<Row[]>;

    /**
     * Query at most one row, or `null` when no row matched.
     * Rejects with `code === "CARDINALITY"` if more than one row matched.
     *
     * @since 0.0.0-alpha.0
     */
    queryOne(sql: string, params?: DbParams, options?: DbQueryOptions): Promise<DbRow | null>;
    queryOne<Row extends DbRow = DbRow>(
      query:
        | SqlFragment
        | SelectBuilder<DB, string, Row>
        | InsertBuilder<DB, string, DbRow, Row>
        | UpdateBuilder<DB, string, DbRow, Row>
        | DeleteBuilder<DB, string, DbRow, Row>,
      options?: DbQueryOptions,
    ): Promise<Row | null>;

    /**
     * Close the handle and release underlying resources. Idempotent.
     *
     * @since 0.0.0-alpha.0
     */
    close(): Promise<void>;

    /**
     * Async disposal hook (`await using`) delegating to `close()`.
     *
     * @since 0.0.0-alpha.0
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Active single-connection database transaction with nested savepoint support.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Transaction<DB extends DbSchema = DbSchema> extends DatabaseHandle<DB> {
    /**
     * Execute `fn` inside a named SQL savepoint (`SAVEPOINT` -> `RELEASE` on
     * resolve, `ROLLBACK TO` + `RELEASE` on reject).
     *
     * @since 0.0.0-alpha.2
     */
    savepoint<R>(name: string, fn: (sp: Transaction<DB>) => Promise<R> | R): Promise<R>;

    /**
     * Nested `transaction()` calls on an active transaction handle always
     * reject with `DbError` (`code === "SQL"`); use `savepoint()` instead.
     *
     * @since 0.0.0-alpha.0
     */
    transaction<R>(fn: (tx: Transaction<DB>) => Promise<R> | R): Promise<R>;
  }

  /**
   * Handle to an open database pool.
   *
   * @since 0.0.0-alpha.0
   */
  export interface Database<DB extends DbSchema = DbSchema> extends DatabaseHandle<DB> {
    /**
     * Execute `fn` inside a database transaction (`COMMIT` on resolve, `ROLLBACK` on reject).
     *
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
   * @since 0.0.0-alpha.2
   */
  export function table<Name extends string, Alias extends string = Name>(
    name: Name,
    opts?: { readonly schema?: string; readonly as?: Alias },
  ): DbTableRef<Name, Alias>;

  /**
   * Construct an explicit SQL column reference (`col("id")` or `col("u", "id")`).
   *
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
    <V = unknown>(name: string, ...args: readonly unknown[]): DbExpr<V>;
    distinct<V = unknown>(name: string, ...args: readonly unknown[]): DbExpr<V>;
  };

  /**
   * Construct an unbound `SELECT` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export function select<DB extends DbSchema = DbSchema>(): SelectBuilder<DB, string, DbRow>;
  export function select<
    DB extends DbSchema = DbSchema,
    T extends (keyof DB & string) | DbTableRef = string,
  >(table: T): SelectBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

  /**
   * Construct an unbound `INSERT INTO` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export function insertInto<
    DB extends DbSchema = DbSchema,
    T extends (keyof DB & string) | DbTableRef = string,
  >(table: T): InsertBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

  /**
   * Construct an unbound `UPDATE` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export function update<
    DB extends DbSchema = DbSchema,
    T extends (keyof DB & string) | DbTableRef = string,
  >(table: T): UpdateBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

  /**
   * Construct an unbound `DELETE FROM` query builder.
   *
   * @since 0.0.0-alpha.2
   */
  export function deleteFrom<
    DB extends DbSchema = DbSchema,
    T extends (keyof DB & string) | DbTableRef = string,
  >(table: T): DeleteBuilder<DB, TableNameOf<T>, TableRow<DB, T>>;

  /**
   * Open a database from a strict configuration object or JSON configuration string.
   *
   * @since 0.0.0-alpha.0
   */
  export function open<DB extends DbSchema = DbSchema>(
    config: DbConfig | string,
  ): Promise<Database<DB>>;

  /**
   * Open a SQLite database (defaults to `":memory:"`).
   *
   * @since 0.0.0-alpha.0
   */
  export function openSqlite<DB extends DbSchema = DbSchema>(
    database?: string,
  ): Promise<Database<DB>>;
}
