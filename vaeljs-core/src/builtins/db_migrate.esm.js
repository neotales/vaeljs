// The `db/migrate` built-in module as seen by `import ... from "vael:db/migrate"`.
//
// The implementation lives in `vael.js`, which the runtime evaluates once per
// realm when `vael-db` is enabled, and calls private host ops registered by
// `vaeljs-core/src/db_migrate.rs`. This file only re-exports the public values
// so every named export shares identity with `Vael.getBuiltInModule("vael:db/migrate")`.
const migrate = Vael.getBuiltInModule("vael:db/migrate");

export const DbError = migrate.DbError;
export const loadMigrations = migrate.loadMigrations;
export const status = migrate.status;
export const plan = migrate.plan;
export const up = migrate.up;
export const down = migrate.down;
export const verify = migrate.verify;
export const reconcile = migrate.reconcile;
export const flatten = migrate.flatten;
