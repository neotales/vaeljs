/**
 * Deterministic SQL migration loader, dry-run planner, multi-driver runner,
 * and reconciliation API for `vael:db/migrate`.
 *
 * Available in the `vjs` (`vaeljs`) runtime by default and in `vaeljs-lite-core` /
 * `vjs-lite` via the opt-in `vael-db`..`vael-db-all` Cargo features (not
 * available on `wasm32`).
 * Supports paired `NNNN_name.up.sql` / `NNNN_name.down.sql` files and
 * single-file `NNNN_name.sql` migrations (`-- migrate:up` / `-- migrate:down`),
 * dialect identifier bindings, read-only `status()` / `plan()`, safe
 * `--step` / `--to` prefix planning, and MySQL/MariaDB dirty reconciliation.
 *
 * @example
 * ```ts
 * import { openSqlite } from "vael:db";
 * import { plan, status, up } from "vael:db/migrate";
 *
 * await using db = await openSqlite(":memory:");
 * const before = await status(db, "./migrations");
 * if (before.pending.length > 0) {
 *   const dryRun = await plan(db, "./migrations");
 *   console.log("Steps:", dryRun.steps.length);
 *   await up(db, "./migrations");
 * }
 * ```
 *
 * Vanilla-JS custom provider handles and configs are accepted anywhere
 * a native handle/config is:
 *
 * @example
 * ```ts
 * import { defineDbProvider, open, registerDbProvider } from "vael:db";
 * import { status, up } from "vael:db/migrate";
 *
 * const d1 = defineDbProvider({
 *   name: "cloudflare-d1",
 *   dialect: "sqlite",
 *   open: async (config) => ({
 *     query: (sqlText, params) => d1Query(config.options, sqlText, params),
 *     execute: (sqlText, params) => d1Execute(config.options, sqlText, params),
 *   }),
 * });
 * registerDbProvider(d1);
 * await using db = await open({ driver: "cloudflare-d1", options: { accountId: "a" } });
 * console.log((await status(db, "./migrations")).pending.length);
 * await up(db, "./migrations");
 * // Or pass the config directly (opened and closed for the call):
 * await up({ driver: "cloudflare-d1", options: { accountId: "a" } }, "./migrations");
 * await up({ provider: d1, options: { accountId: "a" } }, "./migrations");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:db/migrate" {
  /**
   * Re-exported `DbError` constructor shared with `vael:db`.
   *
   * @since 0.0.0-alpha.2
   */
  export const DbError: typeof import("vael:db").DbError;

  /**
   * Error codes thrown on `DbError.code` by `vael:db/migrate` operations.
   *
   * @since 0.0.0-alpha.2
   */
  export type MigrationErrorCode =
    | import("vael:db").DbErrorCode
    | "MIGRATION_INVALID"
    | "MIGRATION_DRIFT"
    | "MIGRATION_DIRTY"
    | "MIGRATION_MISSING_DOWN"
    | "MIGRATION_BASELINE"
    | "MIGRATION_UNTRACKED_OBJECTS"
    | "MIGRATION_UNREGISTERED"
    | "MIGRATION_NOT_DIRTY"
    | "MIGRATION_LOCK_TIMEOUT"
    | "UNSUPPORTED"
    | "IO";

  /**
   * Opaque branded database handle accepted as a migration target.
   *
   * Satisfied by any `Database<DB>` regardless of schema generic
   * parameter `DB`: `Database` carries the `__vaelDatabaseBrand` brand
   * property, so a genuine handle is assignable while a hand-written
   * structural lookalike (`{ dialect, close() {} }`, which lacks the
   * brand) is rejected at compile time. At runtime (DB-12) only a genuine
   * `Database` handle returned by `vael:db` `open()`/`openSqlite()` is
   * accepted either way; structural objects are rejected with
   * `INVALID_PARAM` naming the accepted forms — use `Database` handles,
   * `DbConfig` objects, or DSN strings as migration targets.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationDatabase {
    /**
     * Opaque `Database` brand (type-level only). @since 0.0.0-alpha.22
     */
    readonly __vaelDatabaseBrand: true;
    /** Native SQL dialect of this handle. @since 0.0.0-alpha.2 */
    readonly dialect: import("vael:db").DbDialect;
    /**
     * Close the database pool handle.
     *
     * @example
     * ```ts
     * import { openSqlite } from "vael:db";
     * import { status } from "vael:db/migrate";
     *
     * const db = await openSqlite(":memory:");
     * try {
     *   console.log((await status(db, "./migrations")).pending.length);
     * } finally {
     *   await db.close();
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
  }

  /**
   * Database target accepted by `vael:db/migrate` operations: an open
   * `Database` handle (native or from a vanilla-JS custom provider), a
   * `DbConfig` object, a custom provider config
   * (`{ driver: "cloudflare-d1", options }` by registered name, or
   * `{ provider, options }` inline — opened and closed for the call), or
   * a DSN string (`sqlite:`, `postgres://`, `mysql://`, `mariadb://`,
   * `mssql://`).
   *
   * Custom targets run the identical prepared-migration pipeline
   * (Rust loader/binder/`neotales-migration-v1` checksums/batch
   * splitting) and ledger semantics as native targets, executing the
   * `_vael_migrations` tracking table through the custom handle, and
   * return the exact same frozen result shapes and `DbError` codes
   * (`MIGRATION_DRIFT`, `MIGRATION_DIRTY`, `MIGRATION_MISSING_DOWN`,
   * `MIGRATION_NOT_DIRTY`, ...). Structural `{ dialect, close }`
   * lookalikes are still rejected at runtime (DB-12).
   *
   * @since 0.0.0-alpha.2
   */
  export type MigrationTarget =
    | MigrationDatabase
    | import("vael:db").DbConfig
    | import("vael:db").CustomDbConfig
    | string;

  /**
   * File authoring format of a loaded migration.
   *
   * @since 0.0.0-alpha.2
   */
  export type MigrationFormat = "paired" | "single";

  /**
   * Direction of a migration plan or apply result.
   *
   * @since 0.0.0-alpha.2
   */
  export type MigrationDirection = "up" | "down";

  /**
   * Validated migration definition returned by `loadMigrations()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface LoadedMigration {
    /** Positive integer version (`>= 1`). @since 0.0.0-alpha.2 */
    readonly version: number;
    /** Migration name suffix from the filename. @since 0.0.0-alpha.2 */
    readonly name: string;
    /** SHA-256 checksum domain-tagged by `neotales-migration-v1`. @since 0.0.0-alpha.2 */
    readonly checksum: string;
    /** Whether a down migration script is present. @since 0.0.0-alpha.2 */
    readonly hasDown: boolean;
    /** Whether this migration is marked as an irreversible flatten baseline. @since 0.0.0-alpha.2 */
    readonly baseline: boolean;
    /** Authoring format (`"paired"` or `"single"`). @since 0.0.0-alpha.2 */
    readonly format: MigrationFormat;
    /** Up SQL text. @since 0.0.0-alpha.2 */
    readonly upSql: string;
    /** Down SQL text, or `null` when irreversible. @since 0.0.0-alpha.2 */
    readonly downSql: string | null;
    /** Dialect for which identifier bindings have already been applied, or `null`. @since 0.0.0-alpha.2 */
    readonly boundDriver: import("vael:db").DbDialect | null;
  }

  /**
   * Options for `loadMigrations()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface LoadMigrationsOptions {
    /** Identifier bindings (`{{key}}` -> lowercase SQL identifier). @since 0.0.0-alpha.2 */
    readonly bindings?: Readonly<Record<string, string>>;
    /** Optional version number to mark as an irreversible baseline. @since 0.0.0-alpha.2 */
    readonly baselineVersion?: number;
    /** Optional target dialect to eagerly apply `bindings` and compute dialect checksums. @since 0.0.0-alpha.2 */
    readonly dialect?: import("vael:db").DbDialect;
  }

  /**
   * Common ledger and binding options shared by migration operations.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrateOptions {
    /** Ledger table name (`[a-z_][a-z0-9_]*`, defaults to `"_vael_migrations"`). @since 0.0.0-alpha.2 */
    readonly table?: string;
    /** Target schema for PostgreSQL (`"public"`) or SQL Server (`"dbo"`). @since 0.0.0-alpha.2 */
    readonly schema?: string;
    /** Logical module identity in multi-module ledgers (defaults to `"app"`). @since 0.0.0-alpha.2 */
    readonly module?: string;
    /** Advisory/application lock wait timeout in milliseconds (defaults to `30000`). @since 0.0.0-alpha.2 */
    readonly lockTimeoutMs?: number;
    /** Application objects rejected if already present on unregistered first run. @since 0.0.0-alpha.2 */
    readonly managedObjects?: readonly string[];
    /** Identifier placeholder bindings (`{{key}}` -> lowercase SQL identifier). @since 0.0.0-alpha.2 */
    readonly bindings?: Readonly<Record<string, string>>;
    /** Optional version number to mark as an irreversible baseline. @since 0.0.0-alpha.2 */
    readonly baselineVersion?: number;
  }

  /**
   * Options for dry-run `plan()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigratePlanOptions extends MigrateOptions {
    /** Direction to plan (`"up"` or `"down"`, defaults to `"up"`). @since 0.0.0-alpha.2 */
    readonly direction?: MigrationDirection;
    /** Maximum number of migrations to include (`>= 1`). @since 0.0.0-alpha.2 */
    readonly step?: number;
    /** Target migration version to plan up or down to. @since 0.0.0-alpha.2 */
    readonly to?: number;
  }

  /**
   * Options for `up()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrateUpOptions extends MigrateOptions {
    /** Maximum number of pending migrations to apply (`>= 1`). @since 0.0.0-alpha.2 */
    readonly step?: number;
    /** Inclusive target migration version to apply up to. @since 0.0.0-alpha.2 */
    readonly to?: number;
  }

  /**
   * Options for `down()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrateDownOptions extends MigrateOptions {
    /** Number of applied migrations to revert (`>= 1`, defaults to `1`). @since 0.0.0-alpha.2 */
    readonly step?: number;
    /** Target version to revert down to (`0` reverts all non-baseline migrations). @since 0.0.0-alpha.2 */
    readonly to?: number;
  }

  /**
   * Options for `reconcile()` on MySQL/MariaDB dirty ledgers.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReconcileOptions extends MigrateOptions {
    /** Local migration directory path or pre-loaded migrations. @since 0.0.0-alpha.2 */
    readonly migrations: string | readonly LoadedMigration[];
    /** Operator-verified outcome of the interrupted script. @since 0.0.0-alpha.2 */
    readonly outcome: "applied" | "reverted" | "notApplied";
  }

  /**
   * Options for `flatten()` on SQLite and PostgreSQL.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FlattenOptions extends MigrateOptions {
    /** Legacy migration directory path or pre-loaded migrations. @since 0.0.0-alpha.2 */
    readonly migrations?: string | readonly LoadedMigration[];
    /** Alias for `migrations`. @since 0.0.0-alpha.2 */
    readonly legacy?: string | readonly LoadedMigration[];
    /** Optional inclusive max version when `migrations` also contains newer files. @since 0.0.0-alpha.2 */
    readonly legacyMaxVersion?: number;
    /** Baseline SQL file path or pre-loaded baseline migration. @since 0.0.0-alpha.2 */
    readonly baseline: string | LoadedMigration;
  }

  /**
   * Applied migration entry reported in `MigrationStatus`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AppliedMigrationInfo {
    /** Applied migration version. @since 0.0.0-alpha.2 */
    readonly version: number;
    /** Local migration name if present locally, else `null`. @since 0.0.0-alpha.2 */
    readonly name: string | null;
    /** Recorded SHA-256 checksum. @since 0.0.0-alpha.2 */
    readonly checksum: string;
  }

  /**
   * Pending migration entry reported in `MigrationStatus`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PendingMigrationInfo {
    /** Pending migration version. @since 0.0.0-alpha.2 */
    readonly version: number;
    /** Migration name. @since 0.0.0-alpha.2 */
    readonly name: string;
    /** Expected SHA-256 checksum. @since 0.0.0-alpha.2 */
    readonly checksum: string;
    /** Whether down SQL is present. @since 0.0.0-alpha.2 */
    readonly hasDown: boolean;
    /** Whether marked as a flatten baseline. @since 0.0.0-alpha.2 */
    readonly baseline: boolean;
  }

  /**
   * Redacted drift summary reported by `status()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationDriftInfo {
    /** Machine-readable drift kind (`"modified"`, `"history_drift"`, etc.). @since 0.0.0-alpha.2 */
    readonly kind: string;
    /** Redacted drift description. @since 0.0.0-alpha.2 */
    readonly message: string;
  }

  /**
   * MySQL/MariaDB dirty-ledger marker surfaced by `status()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationDirtyInfo {
    /** Direction of the interrupted operation. @since 0.0.0-alpha.2 */
    readonly direction: MigrationDirection;
    /** Last persisted stage (`"started"`, `"script_done"`, or `"script_failed"`). @since 0.0.0-alpha.2 */
    readonly stage: string;
    /** Migration version being processed when interrupted. @since 0.0.0-alpha.2 */
    readonly version: number;
    /** Expected SHA-256 checksum. @since 0.0.0-alpha.2 */
    readonly checksum: string;
  }

  /**
   * Result of read-only `status()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationStatus {
    /** Target database dialect. @since 0.0.0-alpha.2 */
    readonly driver: import("vael:db").DbDialect;
    /** Module identity. @since 0.0.0-alpha.2 */
    readonly module: string;
    /** Ledger table name. @since 0.0.0-alpha.2 */
    readonly table: string;
    /** Whether ledger tables exist and the module is registered. @since 0.0.0-alpha.2 */
    readonly initialized: boolean;
    /** `true` when there is neither drift nor a dirty marker. @since 0.0.0-alpha.2 */
    readonly healthy: boolean;
    /** Highest applied migration version, or `null`. @since 0.0.0-alpha.2 */
    readonly currentVersion: number | null;
    /** Binding fingerprint for the target dialect and bindings. @since 0.0.0-alpha.2 */
    readonly bindingFingerprint: string;
    /** Applied migrations recorded in the ledger. @since 0.0.0-alpha.2 */
    readonly applied: readonly AppliedMigrationInfo[];
    /** Local migrations not yet applied. @since 0.0.0-alpha.2 */
    readonly pending: readonly PendingMigrationInfo[];
    /** Drift information if local definitions disagree with the ledger, else `null`. @since 0.0.0-alpha.2 */
    readonly drift: MigrationDriftInfo | null;
    /** Dirty marker on MySQL/MariaDB if reconciliation is required, else `null`. @since 0.0.0-alpha.2 */
    readonly dirty: MigrationDirtyInfo | null;
  }

  /**
   * One planned step in `MigrationPlan`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PlannedMigrationStep {
    /** Migration version. @since 0.0.0-alpha.2 */
    readonly version: number;
    /** Migration name. @since 0.0.0-alpha.2 */
    readonly name: string;
    /** Migration SHA-256 checksum. @since 0.0.0-alpha.2 */
    readonly checksum: string;
    /** Dialect-bound SQL script for this step. @since 0.0.0-alpha.2 */
    readonly sql: string;
    /** For SQL Server, pre-split `GO` batches. @since 0.0.0-alpha.2 */
    readonly batches?: readonly string[];
  }

  /**
   * Result of read-only dry-run `plan()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationPlan {
    /** Target database dialect. @since 0.0.0-alpha.2 */
    readonly driver: import("vael:db").DbDialect;
    /** Planned direction. @since 0.0.0-alpha.2 */
    readonly direction: MigrationDirection;
    /** Current applied head version before the plan, or `null`. @since 0.0.0-alpha.2 */
    readonly currentVersion: number | null;
    /** Projected head version after executing the plan, or `null`. @since 0.0.0-alpha.2 */
    readonly targetVersion: number | null;
    /** Ordered steps that would execute. @since 0.0.0-alpha.2 */
    readonly steps: readonly PlannedMigrationStep[];
  }

  /**
   * Summary of one applied or reverted migration.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationSummary {
    /** Migration version. @since 0.0.0-alpha.2 */
    readonly version: number;
    /** Migration name. @since 0.0.0-alpha.2 */
    readonly name: string;
    /** Migration SHA-256 checksum. @since 0.0.0-alpha.2 */
    readonly checksum: string;
  }

  /**
   * Result of `up()` or `down()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationApplyResult {
    /** Target database dialect. @since 0.0.0-alpha.2 */
    readonly driver: import("vael:db").DbDialect;
    /** Applied direction (`"up"` or `"down"`). @since 0.0.0-alpha.2 */
    readonly direction: MigrationDirection;
    /** Migrations applied (for `up`) or reverted (for `down`). @since 0.0.0-alpha.2 */
    readonly applied: readonly MigrationSummary[];
    /** Current applied head version after the operation, or `null`. @since 0.0.0-alpha.2 */
    readonly currentVersion: number | null;
    /** Total number of applied migrations remaining in the ledger. @since 0.0.0-alpha.2 */
    readonly appliedCount: number;
  }

  /**
   * Result of `verify()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface MigrationVerifyResult {
    /** Always `true` when verification succeeds (throws `DbError` on failure). @since 0.0.0-alpha.2 */
    readonly valid: boolean;
    /** Target dialect when verified against a database, or `null` when offline. @since 0.0.0-alpha.2 */
    readonly driver: import("vael:db").DbDialect | null;
    /** Total number of local migrations validated. @since 0.0.0-alpha.2 */
    readonly localCount: number;
    /** Number of applied migrations in the target ledger (`0` when offline). @since 0.0.0-alpha.2 */
    readonly appliedCount: number;
    /** Number of pending migrations. @since 0.0.0-alpha.2 */
    readonly pendingCount: number;
    /** Binding fingerprint for the validated migration set. @since 0.0.0-alpha.2 */
    readonly bindingFingerprint: string;
  }

  /**
   * Load and validate SQL migrations from a local directory.
   *
   * @param dir Path to the migrations directory.
   * @param opts Optional binding, baseline, and dialect options.
   * @returns Frozen array of validated `LoadedMigration` objects sorted by version.
   * @throws {DbError} (`"MIGRATION_INVALID"`, `"IO"`, `"INVALID_PARAM"`) on invalid files or bounds.
   * @example
   * ```ts
   * import { loadMigrations } from "vael:db/migrate";
   *
   * const migrations = await loadMigrations("./migrations", {
   *   bindings: { app_schema: "public" },
   *   dialect: "postgres",
   * });
   * console.log(migrations.map((m) => `${m.version}_${m.name}`));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function loadMigrations(
    dir: string,
    opts?: LoadMigrationsOptions,
  ): Promise<readonly LoadedMigration[]>;

  /**
   * Inspect applied, pending, drift, and dirty state without creating or modifying ledger tables.
   *
   * @param target Open `Database` handle, `DbConfig` object, or DSN string.
   * @param migrations Directory path or pre-loaded `LoadedMigration[]`.
   * @param opts Optional ledger, schema, module, and binding configuration.
   * @returns Read-only migration status snapshot.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"IO"`, `"DATABASE"`) on invalid target/migrations or I/O/database failure.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   * import { status } from "vael:db/migrate";
   *
   * await using db = await openSqlite("./app.db");
   * const state = await status(db, "./migrations");
   * console.log(state.currentVersion, state.pending.length, state.healthy);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function status(
    target: MigrationTarget,
    migrations: string | readonly LoadedMigration[],
    opts?: MigrateOptions,
  ): Promise<MigrationStatus>;

  /**
   * Validate history and render planned `up` or `down` steps without executing writes.
   *
   * @param target Open `Database` handle, `DbConfig` object, or DSN string.
   * @param migrations Directory path or pre-loaded `LoadedMigration[]`.
   * @param opts Optional direction (`"up"` | `"down"`), `step`, `to`, and ledger options.
   * @returns Ordered dry-run plan.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"MIGRATION_DRIFT"`, `"MIGRATION_DIRTY"`, `"MIGRATION_MISSING_DOWN"`, `"MIGRATION_BASELINE"`, `"MIGRATION_UNTRACKED_OBJECTS"`, `"MIGRATION_UNREGISTERED"`, `"IO"`, `"DATABASE"`) on invalid arguments, drift, dirty state, or missing down script.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   * import { plan } from "vael:db/migrate";
   *
   * await using db = await openSqlite("./app.db");
   * const dryRun = await plan(db, "./migrations", { direction: "up", step: 2 });
   * for (const step of dryRun.steps) {
   *   console.log(step.version, step.sql);
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function plan(
    target: MigrationTarget,
    migrations: string | readonly LoadedMigration[],
    opts?: MigratePlanOptions,
  ): Promise<MigrationPlan>;

  /**
   * Apply pending `up` migrations (all, `--step`, or `--to`) atomically where supported.
   *
   * @param target Open `Database` handle, `DbConfig` object, or DSN string.
   * @param migrations Directory path or pre-loaded `LoadedMigration[]`.
   * @param opts Optional `step`, `to`, and ledger configuration.
   * @returns Applied migration summary.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"MIGRATION_DRIFT"`, `"MIGRATION_DIRTY"`, `"MIGRATION_UNTRACKED_OBJECTS"`, `"MIGRATION_LOCK_TIMEOUT"`, `"IO"`, `"DATABASE"`) on invalid migrations, drift, dirty state, lock timeout, or SQL failure.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   * import { up } from "vael:db/migrate";
   *
   * await using db = await openSqlite("./app.db");
   * const result = await up(db, "./migrations");
   * console.log("Head version:", result.currentVersion, "Applied:", result.applied.length);
   * ```
   * @example
   * ```ts
   * import { loadMigrations, up } from "vael:db/migrate";
   *
   * const migrations = await loadMigrations("./migrations", {
   *   bindings: { tenant_schema: "billing" },
   * });
   * const result = await up("postgres://user:pass@127.0.0.1:5432/app", migrations, {
   *   module: "billing",
   *   step: 1,
   *   bindings: { tenant_schema: "billing" },
   * });
   * console.log(result.applied);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function up(
    target: MigrationTarget,
    migrations: string | readonly LoadedMigration[],
    opts?: MigrateUpOptions,
  ): Promise<MigrationApplyResult>;

  /**
   * Revert applied migrations (defaults to `step: 1`; never rolls back all implicitly).
   *
   * @param target Open `Database` handle, `DbConfig` object, or DSN string.
   * @param migrations Directory path or pre-loaded `LoadedMigration[]`.
   * @param opts Optional `step`, `to`, and ledger configuration.
   * @returns Reverted migration summary.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"MIGRATION_DRIFT"`, `"MIGRATION_DIRTY"`, `"MIGRATION_MISSING_DOWN"`, `"MIGRATION_BASELINE"`, `"MIGRATION_UNREGISTERED"`, `"MIGRATION_LOCK_TIMEOUT"`, `"IO"`, `"DATABASE"`) on missing down script, baseline barrier, drift, dirty state, or lock timeout.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   * import { down } from "vael:db/migrate";
   *
   * await using db = await openSqlite("./app.db");
   * const reverted = await down(db, "./migrations", { step: 1 });
   * console.log("Reverted to:", reverted.currentVersion);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function down(
    target: MigrationTarget,
    migrations: string | readonly LoadedMigration[],
    opts?: MigrateDownOptions,
  ): Promise<MigrationApplyResult>;

  /**
   * Verify local migration files and optionally verify consistency with a target database ledger.
   *
   * @param migrations Directory path or pre-loaded `LoadedMigration[]`.
   * @param target Optional `Database` handle, `DbConfig` object, or DSN string.
   * @param opts Optional ledger, schema, module, and binding configuration.
   * @returns Verification summary; throws `DbError` on drift, dirty state, or invalid files.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"MIGRATION_DRIFT"`, `"MIGRATION_DIRTY"`, `"IO"`, `"DATABASE"`) when validation, checksums, or ledger verification fails.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   * import { verify } from "vael:db/migrate";
   *
   * const offline = await verify("./migrations");
   * await using db = await openSqlite("./app.db");
   * const live = await verify("./migrations", db);
   * console.log(offline.localCount, live.pendingCount);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function verify(
    migrations: string | readonly LoadedMigration[],
    target?: MigrationTarget | null,
    opts?: MigrateOptions,
  ): Promise<MigrationVerifyResult>;

  /**
   * Clear a dirty migration marker on MySQL or MariaDB after manual operator inspection.
   *
   * @param target Open `Database` handle, `DbConfig` object, or DSN string.
   * @param opts Migration set, operator-verified outcome, and ledger options.
   * @throws {DbError} (`"UNSUPPORTED"`) on SQLite, PostgreSQL, and SQL Server.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"MIGRATION_NOT_DIRTY"`, `"MIGRATION_UNREGISTERED"`, `"MIGRATION_LOCK_TIMEOUT"`, `"IO"`, `"DATABASE"`) when the ledger is clean, unregistered, or reconciliation fails.
   * @example
   * ```ts
   * import { reconcile } from "vael:db/migrate";
   *
   * await reconcile("mysql://user:pass@127.0.0.1:3306/app", {
   *   migrations: "./migrations",
   *   outcome: "notApplied",
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function reconcile(target: MigrationTarget, opts: ReconcileOptions): Promise<void>;

  /**
   * Replace an exact applied legacy history with an irreversible baseline on SQLite or PostgreSQL.
   *
   * @param target Open `Database` handle, `DbConfig` object, or DSN string.
   * @param manifest Legacy migrations, baseline file or definition, and ledger options.
   * @throws {DbError} (`"UNSUPPORTED"`) on MySQL, MariaDB, and SQL Server.
   * @throws {DbError} (`"CLOSED"`, `"CONFIG"`, `"DRIVER_UNAVAILABLE"`, `"INVALID_PARAM"`, `"MIGRATION_INVALID"`, `"MIGRATION_DRIFT"`, `"MIGRATION_UNREGISTERED"`, `"MIGRATION_LOCK_TIMEOUT"`, `"IO"`, `"DATABASE"`) when history mismatches, module is unregistered, or flattening fails.
   * @example
   * ```ts
   * import { openSqlite } from "vael:db";
   * import { flatten } from "vael:db/migrate";
   *
   * await using db = await openSqlite("./app.db");
   * await flatten(db, {
   *   legacy: "./migrations-legacy",
   *   baseline: "./migrations/0010_baseline.up.sql",
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function flatten(target: MigrationTarget, manifest: FlattenOptions): Promise<void>;
}
