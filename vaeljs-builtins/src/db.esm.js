// The `db` built-in module as seen by `import ... from "vael:db"`.
//
// The implementation lives in `db.js`, which each runtime evaluates once per
// realm with its native host ops. This file only re-exports the public values
// so every named export shares identity with `Vael.getBuiltInModule("vael:db")`.
const db = Vael.getBuiltInModule("vael:db");

export const DbError = db.DbError;
export const col = db.col;
export const defineDbProvider = db.defineDbProvider;
export const deleteFrom = db.deleteFrom;
export const func = db.func;
export const insertInto = db.insertInto;
export const listDbProviders = db.listDbProviders;
export const open = db.open;
export const openSqlite = db.openSqlite;
export const registerDbProvider = db.registerDbProvider;
export const select = db.select;
export const sql = db.sql;
export const table = db.table;
export const unregisterDbProvider = db.unregisterDbProvider;
export const update = db.update;
