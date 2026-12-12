/**
 * Synchronous SQLite on the V8 runtime with the `vael-db` feature.
 * Extension loading is disabled. Close databases explicitly or use `using`.
 * Only approved connection-local and read-only PRAGMAs are allowed.
 * SQL execution is bounded to approximately 10 million SQLite VM steps
 * per call; statements that return rows may step at most 100,000 rows.
 * @since Unreleased
 */
declare module "node:sqlite" {
  export interface DatabaseOptions {
    open?: boolean;
    readOnly?: boolean;
    enableForeignKeyConstraints?: boolean;
    enableDoubleQuotedStringLiterals?: boolean;
    allowExtension?: false;
    /** Busy timeout in milliseconds, from 0 to 60,000. Defaults to zero. */
    timeout?: number;
  }
  export type SQLInputValue = null | number | bigint | string | Uint8Array;
  export type SQLOutputValue = SQLInputValue;
  export type Row = Record<string, SQLOutputValue>;
  export type Bindings = SQLInputValue[] | [Record<string, SQLInputValue>, ...SQLInputValue[]];
  export interface Column {
    name: string;
    column: string | null;
    database: string | null;
    table: string | null;
    type: string | null;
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
    prepare(sql: string): StatementSync;
    /** Returns null for an in-memory database or an unknown database name.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.location()); // null
     * ```
     */
    location(dbName?: string): string | null;
    /** Throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.function("one", () => 1); } catch (error) { console.log(String(error)); }
     * ```
     */
    function(name: string, fn: (...args: SQLOutputValue[]) => SQLInputValue): never;
    /** Throws `ERR_NOT_IMPLEMENTED`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * try { db.function("one", { deterministic: true }, () => 1); } catch (error) {}
     * ```
     */
    function(name: string, options: object, fn: (...args: SQLOutputValue[]) => SQLInputValue): never;
    /** Closes the database if it is still open.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (id)");
     * ```
     */
    [Symbol.dispose](): void;
  }
  export class StatementSync {
    private constructor();
    /** Releases the statement slot immediately. Repeated calls are safe; other operations throw `ERR_INVALID_STATE` after close.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const stmt = db.prepare("SELECT 1");
     * stmt.close();
     * ```
     */
    close(): void;
    /** Releases the statement slot, like `close()`.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * using stmt = db.prepare("SELECT 1");
     * console.log(stmt.get());
     * ```
     */
    [Symbol.dispose](): void;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.prepare("SELECT 1 AS value UNION ALL SELECT 2").all());
     * ```
     */
    all(...params: Bindings): Row[];
    /** Returns undefined when no row matches.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.prepare("SELECT :value AS item").get({ value: "first" }));
     * ```
     */
    get(...params: Bindings): Row | undefined;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * db.exec("CREATE TABLE items (value TEXT)");
     * console.log(db.prepare("INSERT INTO items VALUES (?)").run("first").changes);
     * ```
     */
    run(...params: Bindings): { changes: number | bigint; lastInsertRowid: number | bigint };
    /** Materializes the bounded result before returning an iterator.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * for (const row of db.prepare("SELECT 1 AS value").iterate()) console.log(row.value);
     * ```
     */
    iterate(...params: Bindings): IterableIterator<Row>;
    /** @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * console.log(db.prepare("SELECT 1 AS value").columns()[0].name);
     * ```
     */
    columns(): Column[];
    readonly expandedSQL: string | null;
    readonly sourceSQL: string;
    /** Defaults to true. Ambiguous bare names always throw.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const statement = db.prepare("SELECT :id AS id");
     * statement.setAllowBareNamedParameters(false);
     * console.log(statement.get({ ":id": 1 }));
     * ```
     */
    setAllowBareNamedParameters(enabled: boolean): void;
    /** When false, an integer outside the safe Number range causes a RangeError.
     * @example
     * ```ts
     * import { DatabaseSync } from "node:sqlite";
     * using db = new DatabaseSync(":memory:");
     * const statement = db.prepare("SELECT 9007199254740993 AS id");
     * statement.setReadBigInts(true);
     * console.log(statement.get()?.id);
     * ```
     */
    setReadBigInts(enabled: boolean): void;
  }
  export const constants: Readonly<Record<string, number>>;
  /** Rejects with `ERR_NOT_IMPLEMENTED`.
   * @example
   * ```ts
   * import { backup, DatabaseSync } from "node:sqlite";
   * using db = new DatabaseSync(":memory:");
   * await backup(db, "backup.sqlite").catch((error) => console.log(String(error)));
   * ```
   */
  export function backup(source: DatabaseSync, path: string, options?: object): Promise<never>;
  const sqlite: {
    DatabaseSync: typeof DatabaseSync;
    StatementSync: typeof StatementSync;
    constants: typeof constants;
    backup: typeof backup;
  };
  export default sqlite;
}
