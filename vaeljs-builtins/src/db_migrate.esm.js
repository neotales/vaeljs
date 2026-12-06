// The `db/migrate` built-in module as seen by `import ... from "vael:db/migrate"`.
//
// The implementation lives in `db_migrate.js`, which each runtime evaluates
// once per realm with its native host ops. This file only re-exports the public
// values so every named export shares identity with
// `Vael.getBuiltInModule("vael:db/migrate")`.
const migrate = Vael.getBuiltInModule("vael:db/migrate");

export const DbError = migrate.DbError;
export const down = migrate.down;
export const flatten = migrate.flatten;
export const loadMigrations = migrate.loadMigrations;
export const plan = migrate.plan;
export const reconcile = migrate.reconcile;
export const status = migrate.status;
export const up = migrate.up;
export const verify = migrate.verify;
