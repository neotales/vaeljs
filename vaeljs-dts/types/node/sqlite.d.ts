/**
 * Synchronous SQLite shared by the V8 and QuickJS runtimes. Native builds
 * provide this module on both engines; `wasm32` builds exclude it.
 *
 * Security policy: extension loading is disabled at the C layer, the VaelJS
 * sandbox authorizer cannot be relaxed by `setAuthorizer`, and the SQLite
 * session extension is not compiled in this build
 * (`createSession`/`applyChangeset` throw `ERR_NOT_IMPLEMENTED`).
 *
 * Resource limits (NSQL-16): every limit below throws `ERR_OUT_OF_RANGE`
 * (or `ERR_INVALID_STATE` where noted) when exceeded, and is a VaelJS
 * hardening bound rather than a Node behaviour —
 * - at most 100,000 rows materialised by one `all()`/`get()` call
 *   (`iterate()` streams and is not row-capped);
 * - at most 32 MiB of binding + row payload per call, including values
 *   returned from JavaScript callbacks and aggregate accumulators;
 * - at most 256 live statements per database (tag-store capacity is
 *   clamped to this budget);
 * - at most 64 distinct user functions/aggregates per database
 *   (re-registering the same name/arity/kind replaces it for free);
 * - at most 32 open databases per runtime;
 * - at most 1 MiB of SQL text per statement;
 * - at most 128 MiB per database file/image, including the `temp` schema
 *   (page caps are derived from each schema's live page size).
 *
 * `VACUUM` (including plain `VACUUM` on `:memory:`) works on
 * filesystem-confined connections; guest `ATTACH` and `VACUUM INTO <path>`
 * remain denied.
 * @since Unreleased
 */
declare module "node:sqlite" {
  export type SQLInputValue =
    | null
    | undefined
    | boolean
    | number
    | bigint
    | string
    | Uint8Array
    | ArrayBufferView
    | ArrayBuffer;
  export type SQLOutputValue = null | number | bigint | string | Uint8Array;
  export type Row = Record<string, SQLOutputValue>;
  export type Bindings = SQLInputValue[] | [Record<string, SQLInputValue>, ...SQLInputValue[]];

  export interface DatabaseOptions {
    open?: boolean;
    readOnly?: boolean;
    enableForeignKeyConstraints?: boolean;
    enableDoubleQuotedStringLiterals?: boolean;
    /**
     * Throws `ERR_SQLITE_EXTENSION_DISABLED` when `true`; extensions are
     * always disabled in this build.
     */
    allowExtension?: boolean;
    /**
     * Throws `ERR_INVALID_STATE` when `true`; extension loading is disabled
     * by policy at both layers.
     */
    enableLoadExtension?: boolean;
    /**
     * Enables SQLite defensive mode (default `true`). Defensive mode rejects
     * `PRAGMA writable_schema`, shadow-table writes, and other operations that
     * can corrupt `sqlite_schema`.
     *
     * Disabling defensive mode is only possible for filesystem-backed,
     * writable connections. `enableDefensive(false)` throws
     * `ERR_ACCESS_DENIED` when the runtime confines SQLite to `:memory:` (for
     * example when `node:fs` is blocked), because the filesystem sandbox is
     * then the only remaining isolation and schema-corruption protection must
     * stay enabled.
     */
    defensive?: boolean;
    readBigInts?: boolean;
    returnArrays?: boolean;
    allowBareNamedParameters?: boolean;
    allowUnknownNamedParameters?: boolean;
    /** Busy timeout in milliseconds, from 0 to 60,000. Defaults to zero. */
    timeout?: number;
    limits?: Partial<SqliteLimits>;
  }

  export interface SqliteLimits {
    length: number;
    sqlLength: number;
    column: number;
    exprDepth: number;
    compoundSelect: number;
    vdbeOp: number;
    functionArg: number;
    attach: number;
    likePatternLength: number;
    variableNumber: number;
    triggerDepth: number;
  }

  export type LimitName = keyof SqliteLimits;

  export type AuthorizerAction =
    | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17
    | 18 | 19 | 20 | 21 | 22 | 23 | 24 | 25 | 26 | 27 | 28 | 29 | 30 | 31 | 32 | 33;

  export interface StatementOptions {
    readBigInts?: boolean;
    returnArrays?: boolean;
    allowBareNamedParameters?: boolean;
    allowUnknownNamedParameters?: boolean;
    /**
     * When `true`, the statement is not finalized by garbage collection and
     * must be closed explicitly with `close()` (NSQL-11). The default
     * (`false`) finalizes unreferenced statements automatically.
     */
    persistent?: boolean;
  }

  export interface FunctionOptions {
    deterministic?: boolean;
    directOnly?: boolean;
    useBigIntArguments?: boolean;
    varargs?: boolean;
  }

  export interface AggregateOptions extends FunctionOptions {
    start: SQLOutputValue | (() => SQLInputValue);
    step: (accumulator: SQLOutputValue, ...args: SQLOutputValue[]) => SQLInputValue;
    result?: (accumulator: SQLOutputValue) => SQLInputValue;
    inverse?: (accumulator: SQLOutputValue, ...args: SQLOutputValue[]) => SQLInputValue;
  }

  export interface BackupOptions {
    /** Pages copied per step, from 1 to 2147483647. Defaults to 100. */
    rate?: number;
    source?: string;
    target?: string;
    /** Throwing aborts the backup and rejects with the thrown error. */
    progress?: (info: { totalPages: number; remainingPages: number }) => void;
  }

  export interface Column {
    name: string;
    column: string | null;
    database: string | null;
    table: string | null;
    type: string | null;
  }

  export interface StatementRunResult {
    changes: number | bigint;
    lastInsertRowid: number | bigint;
  }

  export class DatabaseSync {
    /**
     * Opens a database. Filesystem access is refused when the runtime blocks
     * `node:fs`, `node:fs/promises`, or `vael:fs` (only `:memory:` is allowed).
     * Option bags are read through own properties, so `Object.prototype`
     * pollution cannot change connection behavior.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:", { enableForeignKeyConstraints: true });
     * db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
     * ```
     */
    constructor(location: string, options?: DatabaseOptions);
    readonly isOpen: boolean;
    readonly isTransaction: boolean;
    readonly limits: SqliteLimits;
    /**
     * Opens a database that was constructed with `{ open: false }`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:", { open: false });
     * db.open();
     * console.log(db.isOpen); // true
     * ```
     */
    open(): void;
    /**
     * Closes the connection and invalidates its statements. Unclosed handles
     * are also released by garbage collection.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * const db = new DatabaseSync(":memory:");
     * db.close();
     * ```
     */
    close(): void;
    /**
     * Executes one or more SQL statements.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY)");
     * db.exec("INSERT INTO items DEFAULT VALUES");
     * ```
     */
    exec(sql: string): void;
    /**
     * Prepares a statement. Identical SQL in distinct `StatementSync` objects
     * is prepared separately so `stat()` counters never alias.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const query = db.prepare("SELECT ?1 AS value");
     * console.log(query.get(42));
     * ```
     */
    prepare(sql: string, options?: StatementOptions): StatementSync;
    /**
     * Returns the file path for a schema, or `null` for an in-memory schema or
     * an unknown database name.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.location()); // null
     * ```
     */
    location(dbName?: string): string | null;
    /**
     * Enables or disables defensive mode. Disabling throws
     * `ERR_ACCESS_DENIED` when the runtime confines SQLite to `:memory:`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * const db = new DatabaseSync(":memory:");
     * db.enableDefensive(true);
     * db.close();
     * ```
     */
    enableDefensive(active: boolean): void;
    /**
     * Registers a scalar SQL function. Arguments and the return value use the
     * `SQLOutputValue` subset (null, number, bigint, string, or bytes).
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.function("double", { deterministic: true }, (value) => Number(value) * 2);
     * console.log(db.prepare("SELECT double(21) AS value").get());
     * ```
     */
    function(name: string, fn: (...args: SQLOutputValue[]) => SQLInputValue): void;
    /**
     * Registers a scalar SQL function with options such as `deterministic`,
     * `directOnly`, `useBigIntArguments`, and `varargs`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.function("add", { deterministic: true }, (a, b) => Number(a) + Number(b));
     * console.log(db.prepare("SELECT add(20, 22) AS value").get());
     * ```
     */
    function(name: string, options: FunctionOptions, fn: (...args: SQLOutputValue[]) => SQLInputValue): void;
    /**
     * Registers an aggregate. `start` initializes the empty-set accumulator,
     * so `SUM`-style aggregates return their natural zero value.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.aggregate("total", { start: 0, step: (acc, value) => Number(acc) + Number(value) });
     * console.log(db.prepare("SELECT total(value) AS total FROM (SELECT 1 AS value UNION ALL SELECT 2)").get());
     * ```
     */
    aggregate(name: string, options: AggregateOptions): void;
    /**
     * Installs a user authorizer inside the mandatory VaelJS policy. It can
     * only deny or ignore actions; it can never allow `ATTACH`, extension
     * loading, or unsafe PRAGMAs that the baseline already denies.
     * @example
     * ```ts
     * import { DatabaseSync, constants } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.setAuthorizer((action) => action === constants.SQLITE_READ ? constants.SQLITE_DENY : constants.SQLITE_OK);
     * db.exec("CREATE TABLE items (id INTEGER)");
     * ```
     */
    setAuthorizer(callback: ((action: number, arg1: string | null, arg2: string | null, database: string | null, accessor: string | null) => number) | null): void;
    /**
     * Serializes a schema to a SQLite database image. Images larger than
     * 32 MiB are rejected before allocation.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id INTEGER)");
     * const image = db.serialize();
     * console.log(image.byteLength > 0); // true
     * ```
     */
    serialize(dbName?: string): Uint8Array;
    /**
     * Replaces a schema with a serialized image. Read-only connections install
     * a read-only image, and the image is capped at 32 MiB.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id INTEGER)");
     * const target = new DatabaseSync(":memory:", { open: false });
     * target.deserialize(db.serialize(), { db: "main" });
     * ```
     */
    deserialize(buffer: Uint8Array | ArrayBufferView | ArrayBuffer, options?: { db?: string }): void;
    /**
     * Creates a bounded LRU store for tagged template SQL. The effective
     * capacity is clamped to the 256 live-statement budget, so the store
     * evicts its oldest statement instead of throwing past 256 templates
     * (NSQL-01). `clear()` succeeds even after the database was closed.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const store = db.createTagStore(16);
     * db.exec("CREATE TABLE items (id INTEGER)");
     * store.run`INSERT INTO items (id) VALUES (${1})`;
     * console.log(store.all`SELECT id FROM items`);
     * ```
     */
    createTagStore(maxSize?: number): SQLTagStore;
    /**
     * Throws `ERR_NOT_IMPLEMENTED`; virtual table modules are not available.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.createModule("eponymous", {}); } catch (error) { console.log(error.code); }
     * ```
     */
    createModule(name: string, options: object): never;
    /**
     * Throws `ERR_NOT_IMPLEMENTED`; the session extension is not compiled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.createSession(); } catch (error) { console.log(error.code); }
     * ```
     */
    createSession(): never;
    /**
     * Throws `ERR_NOT_IMPLEMENTED`; the session extension is not compiled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.applyChangeset(new Uint8Array()); } catch (error) { console.log(error.code); }
     * ```
     */
    applyChangeset(...args: unknown[]): never;
    /**
     * Throws `ERR_INVALID_STATE`; extension loading is disabled at both the
     * JavaScript and SQLite C layers.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.enableLoadExtension(true); } catch (error) { console.log(error.code); }
     * ```
     */
    enableLoadExtension(active: boolean): never;
    /**
     * Throws `ERR_INVALID_STATE`; extension loading is disabled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.loadExtension("/tmp/x"); } catch (error) { console.log(error.code); }
     * ```
     */
    loadExtension(path: string): never;
    /**
     * Closes the database when leaving a `using` scope.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * {
     *   using db = new DatabaseSync(":memory:");
     *   db.exec("CREATE TABLE items (id INTEGER)");
     * }
     * ```
     */
    [Symbol.dispose](): void;
  }

  export class StatementSync {
    private constructor();
    /**
     * Releases the statement slot. A second close throws `ERR_INVALID_STATE`,
     * and every method throws after `close()` or `db.close()`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1");
     * stmt.close();
     * ```
     */
    close(): void;
    /**
     * Closes the statement when leaving a `using` scope.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * {
     *   using stmt = db.prepare("SELECT 1 AS one");
     *   console.log(stmt.get());
     * }
     * ```
     */
    [Symbol.dispose](): void;
    /**
     * Returns all rows. With `returnArrays`, each row is an array instead of a
     * null-prototype object.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id INTEGER)");
     * db.exec("INSERT INTO items (id) VALUES (1), (2)");
     * console.log(db.prepare("SELECT id FROM items ORDER BY id").all());
     * ```
     */
    all(...params: Bindings): Row[] | SQLOutputValue[][];
    /**
     * Returns the first row, or `undefined` when the result set is empty.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.prepare("SELECT 42 AS value").get());
     * ```
     */
    get(...params: Bindings): Row | SQLOutputValue[] | undefined;
    /**
     * Executes a statement and returns the change count and last insert rowid.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY)");
     * console.log(db.prepare("INSERT INTO items DEFAULT VALUES").run());
     * ```
     */
    run(...params: Bindings): StatementRunResult;
    /**
     * Returns a streaming iterator over the rows (NSQL-03): the statement
     * is prepared and bound once, then stepped one row per `next()`.
     * Leaving the loop early (or calling the iterator's `return()`) finalizes
     * the cursor immediately. Streaming is not subject to the 100,000-row
     * materialisation cap that bounds `all()`/`get()`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * for (const row of db.prepare("SELECT value FROM (SELECT 1 AS value UNION ALL SELECT 2)").iterate()) {
     *   console.log(row.value);
     * }
     * ```
     */
    iterate(...params: Bindings): IterableIterator<Row | SQLOutputValue[]>;
    /**
     * Returns column metadata for the prepared statement.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.prepare("SELECT 1 AS answer").columns());
     * ```
     */
    columns(): Column[];
    /**
     * SQL text with the most recent execution's bound values expanded.
     * Computed lazily on first read after an execution (NSQL-02), and
     * cached until the next execution; `null` when SQLite cannot produce
     * an expansion (for example past the length limit).
     */
    readonly expandedSQL: string | null;
    readonly sourceSQL: string;
    /**
     * Returns one SQLite statement counter, scoped to this `StatementSync`
     * instance. Throws `ERR_INVALID_STATE` after the statement or database is
     * closed.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1");
     * stmt.get();
     * console.log(stmt.stat("vmStep") >= 0); // true
     * ```
     */
    stat(counter: "fullscanStep" | "sort" | "autoindex" | "vmStep" | "reprepare" | "run" | "filterMiss" | "filterHit" | "memused"): number;
    /**
     * Resets the statement's resettable counters.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1");
     * stmt.get();
     * stmt.resetStats();
     * ```
     */
    resetStats(): void;
    /**
     * Controls whether bare names may bind prefixed parameters.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT :value AS value");
     * stmt.setAllowBareNamedParameters(true);
     * console.log(stmt.get({ value: 7 }));
     * ```
     */
    setAllowBareNamedParameters(enabled: boolean): void;
    /**
     * Controls whether unknown named parameters are ignored.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1 AS value");
     * stmt.setAllowUnknownNamedParameters(true);
     * console.log(stmt.get({ unused: 1 }));
     * ```
     */
    setAllowUnknownNamedParameters(enabled: boolean): void;
    /**
     * Reads INTEGER columns as BigInt.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 9007199254740993 AS value");
     * stmt.setReadBigInts(true);
     * console.log(stmt.get());
     * ```
     */
    setReadBigInts(enabled: boolean): void;
    /**
     * Returns rows as arrays instead of null-prototype objects.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1 AS a, 2 AS b");
     * stmt.setReturnArrays(true);
     * console.log(stmt.get());
     * ```
     */
    setReturnArrays(enabled: boolean): void;
  }

  export class SQLTagStore {
    private constructor();
    readonly capacity: number;
    readonly size: number;
    readonly db: DatabaseSync;
    /**
     * Returns all rows for a tagged template query. Template segments are
     * validated, and cached statements are invalidated when the database is
     * closed and reopened.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const store = db.createTagStore();
     * db.exec("CREATE TABLE items (id INTEGER)");
     * store.run`INSERT INTO items (id) VALUES (${1}), (${2})`;
     * console.log(store.all`SELECT id FROM items ORDER BY id`);
     * ```
     */
    all(strings: TemplateStringsArray, ...values: SQLInputValue[]): Row[] | SQLOutputValue[][];
    /**
     * Returns the first row for a tagged template query.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const store = db.createTagStore();
     * console.log(store.get`SELECT ${42} AS value`);
     * ```
     */
    get(strings: TemplateStringsArray, ...values: SQLInputValue[]): Row | SQLOutputValue[] | undefined;
    /**
     * Executes a tagged template statement.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const store = db.createTagStore();
     * db.exec("CREATE TABLE items (id INTEGER)");
     * console.log(store.run`INSERT INTO items (id) VALUES (${1})`);
     * ```
     */
    run(strings: TemplateStringsArray, ...values: SQLInputValue[]): StatementRunResult;
    /**
     * Returns an iterator for a tagged template query.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const store = db.createTagStore();
     * for (const row of store.iterate`SELECT value FROM (SELECT 1 AS value UNION ALL SELECT 2)`) {
     *   console.log(row.value);
     * }
     * ```
     */
    iterate(strings: TemplateStringsArray, ...values: SQLInputValue[]): IterableIterator<Row | SQLOutputValue[]>;
    /**
     * Closes every cached statement and empties the store. Safe to call after
     * `db.close()`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const store = db.createTagStore();
     * store.clear();
     * console.log(store.size); // 0
     * ```
     */
    clear(): void;
  }

  /**
   * Declared for API parity. The session extension is not compiled in this
   * build, so constructing this class throws `ERR_ILLEGAL_CONSTRUCTOR`.
   */
  export class Session {
    private constructor();
    /**
     * Throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { DatabaseSync, Session } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { new Session(); } catch (error) { console.log(error.code); }
     * ```
     */
    changeset(): never;
    /**
     * Throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { DatabaseSync, Session } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { new Session(); } catch (error) { console.log(error.code); }
     * ```
     */
    patchset(): never;
    /**
     * Throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { DatabaseSync, Session } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { new Session(); } catch (error) { console.log(error.code); }
     * ```
     */
    close(): never;
  }

  /**
   * Frozen SQLite authorizer/result constants. Mutation attempts are silent
   * (or throw in strict mode) and never change the exported values.
   */
  export const constants: Readonly<Record<string, number>>;
  /**
   * Copies a database image into a destination path. Progress-callback
   * exceptions abort the backup and reject the returned promise.
   *
   * The copy runs synchronously and blocks the isolate thread for its
   * duration (NSQL-12); busy/locked waits share a bounded 5-second
   * deadline after which the backup rejects with `ERR_SQLITE_ERROR`.
   * @example
   * ```ts
   * import { backup, DatabaseSync } from "node:sqlite";
   * using db = new DatabaseSync(":memory:");
   * db.exec("CREATE TABLE items (id INTEGER)");
   * await backup(db, "backup.sqlite");
   * ```
   */
  export function backup(sourceDb: DatabaseSync, path: string, options?: BackupOptions): Promise<number>;
  export { DatabaseSync as Database, StatementSync as Statement };
  const sqlite: {
    Database: typeof DatabaseSync;
    DatabaseSync: typeof DatabaseSync;
    Session: typeof Session;
    SQLTagStore: typeof SQLTagStore;
    Statement: typeof StatementSync;
    StatementSync: typeof StatementSync;
    backup: typeof backup;
    constants: typeof constants;
  };
  export default sqlite;
}
