/**
 * Synchronous SQLite shared by the V8 and QuickJS runtimes. Native builds
 * provide this module on both engines; `wasm32` builds exclude it.
 * Extension loading is disabled by policy, the VaelJS sandbox authorizer
 * cannot be relaxed by `setAuthorizer`, and the SQLite session extension is
 * not compiled in this build (`createSession`/`applyChangeset` throw
 * `ERR_NOT_IMPLEMENTED`).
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
    /** Ignored; VaelJS rejects `true` because extensions are disabled. */
    allowExtension?: boolean;
    /** VaelJS rejects `true`; extension loading is disabled by policy. */
    enableLoadExtension?: boolean;
    defensive?: boolean;
    readBigInts?: boolean;
    returnArrays?: boolean;
    allowBareNamedParameters?: boolean;
    allowUnknownNamedParameters?: boolean;
    /** Busy timeout in milliseconds, from 0 to 60,000. Defaults to zero. */
    timeout?: number;
    limits?: SqliteLimits;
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
    persistent?: boolean;
  }

  export interface FunctionOptions {
    deterministic?: boolean;
    directOnly?: boolean;
    useBigIntArguments?: boolean;
    varargs?: boolean;
  }

  export interface AggregateOptions extends FunctionOptions {
    start: SQLInputValue | (() => SQLInputValue);
    step: (accumulator: SQLInputValue, ...args: SQLInputValue[]) => SQLInputValue;
    result?: (accumulator: SQLInputValue) => SQLInputValue;
    inverse?: (accumulator: SQLInputValue, ...args: SQLInputValue[]) => SQLInputValue;
  }

  export interface BackupOptions {
    rate?: number;
    source?: string;
    target?: string;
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
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    constructor(location: string, options?: DatabaseOptions);
    readonly isOpen: boolean;
    readonly isTransaction: boolean;
    readonly limits: SqliteLimits;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:", { open: false });
     * db.open();
     * ```
     */
    open(): void;
    /** Closes the connection and invalidates its statements.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * const db = new DatabaseSync(":memory:");
     * db.close();
     * ```
     */
    close(): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY)");
     * ```
     */
    exec(sql: string): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const query = db.prepare("SELECT ?1 AS value");
     * ```
     */
    prepare(sql: string, options?: StatementOptions): StatementSync;
    /** Returns null for an in-memory database or an unknown database name.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.location()); // null
     * ```
     */
    location(dbName?: string): string | null;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    enableDefensive(active: boolean): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.function("double", { deterministic: true }, (value) => Number(value) * 2);
     * console.log(db.prepare("SELECT double(21) AS value").get());
     * ```
     */
    function(name: string, fn: (...args: SQLInputValue[]) => SQLInputValue): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    function(name: string, options: FunctionOptions, fn: (...args: SQLInputValue[]) => SQLInputValue): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.aggregate("sum", { start: 0, step: (acc, value) => Number(acc) + Number(value) });
     * ```
     */
    aggregate(name: string, options: AggregateOptions): void;
    /** Installs a user authorizer inside the mandatory VaelJS policy. It can
     * only deny or ignore actions; it can never allow ATTACH, extension
     * loading, or unsafe PRAGMAs that the baseline already denies.
     * @example
     * ```ts
     * import { DatabaseSync, constants } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.setAuthorizer((action) => action === constants.SQLITE_READ ? constants.SQLITE_DENY : constants.SQLITE_OK);
     * ```
     */
    setAuthorizer(callback: ((action: number, arg1: string | null, arg2: string | null, database: string | null, accessor: string | null) => number) | null): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const image = db.serialize();
     * console.log(image.byteLength);
     * ```
     */
    serialize(dbName?: string): Uint8Array;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * const db = new DatabaseSync(":memory:");
     * const target = new DatabaseSync(":memory:");
     * target.deserialize(db.serialize(), { db: "main" });
     * ```
     */
    deserialize(buffer: Uint8Array | ArrayBufferView | ArrayBuffer, options?: { db?: string }): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    createTagStore(maxSize?: number): SQLTagStore;
    /** Throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.createModule("eponymous", {});
     * ```
     */
    createModule(name: string, options: object): never;
    /** Throws `ERR_NOT_IMPLEMENTED`; the session extension is not compiled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.createSession(); } catch (error) { console.log(error.code); }
     * ```
     */
    createSession(): never;
    /** Throws `ERR_NOT_IMPLEMENTED`; the session extension is not compiled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.applyChangeset(new Uint8Array()); } catch (error) { console.log(error.code); }
     * ```
     */
    applyChangeset(...args: unknown[]): never;
    /** Throws `ERR_INVALID_STATE`; extension loading is disabled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.enableLoadExtension(true); } catch (error) { console.log(error.code); }
     * ```
     */
    enableLoadExtension(active: boolean): never;
    /** Throws `ERR_INVALID_STATE`; extension loading is disabled.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.loadExtension("/tmp/x"); } catch (error) { console.log(error.code); }
     * ```
     */
    loadExtension(path: string): never;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    [Symbol.dispose](): void;
  }

  export class StatementSync {
    private constructor();
    /** Releases the statement slot. A second close throws `ERR_INVALID_STATE`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1");
     * stmt.close();
     * ```
     */
    close(): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    [Symbol.dispose](): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    all(...params: Bindings): Row[] | SQLOutputValue[][];
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    get(...params: Bindings): Row | SQLOutputValue[] | undefined;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    run(...params: Bindings): StatementRunResult;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    iterate(...params: Bindings): IterableIterator<Row | SQLOutputValue[]>;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    columns(): Column[];
    readonly expandedSQL: string | null;
    readonly sourceSQL: string;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    stat(counter: "fullscanStep" | "sort" | "autoindex" | "vmStep" | "reprepare" | "run" | "filterMiss" | "filterHit" | "memused"): number;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    resetStats(): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    setAllowBareNamedParameters(enabled: boolean): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    setAllowUnknownNamedParameters(enabled: boolean): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    setReadBigInts(enabled: boolean): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    setReturnArrays(enabled: boolean): void;
  }

  export class SQLTagStore {
    private constructor();
    readonly capacity: number;
    readonly size: number;
    readonly db: DatabaseSync;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    all(strings: TemplateStringsArray, ...values: SQLInputValue[]): Row[];
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    get(strings: TemplateStringsArray, ...values: SQLInputValue[]): Row | undefined;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    run(strings: TemplateStringsArray, ...values: SQLInputValue[]): StatementRunResult;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    iterate(strings: TemplateStringsArray, ...values: SQLInputValue[]): IterableIterator<Row>;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    clear(): void;
  }

  /** Declared for API parity. The session extension is not compiled in this
   * build, so constructing this class throws `ERR_ILLEGAL_CONSTRUCTOR`. */
  export class Session {
    private constructor();
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    changeset(): never;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    patchset(): never;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * ```
     */
    close(): never;
  }

  export const constants: Readonly<Record<string, number>>;
  /** Copies a database image into a destination path.
   * @example
   * ```ts
   * import { backup, DatabaseSync } from "node:sqlite";
   * using db = new DatabaseSync(":memory:");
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
