//! Shared metadata and ECMAScript source for the `vael:db` and
//! `vael:db/migrate` built-in modules.
//!
//! The runtime logic lives in `db.js` (`(function installVaelDb(host) { ... })`)
//! and `db_migrate.js` (`(function installVaelDbMigrate(host) { ... })`),
//! parameterized by engine-provided database/migration host ops, an `isProxy`
//! predicate, and handle metadata bridge hooks. Neither file depends on V8 or
//! QuickJS.

use crate::{Backend, BuiltinModule};

/// The canonical `vael:db` module specifier and registry key.
pub const SPECIFIER: &str = "vael:db";

/// The canonical `vael:db/migrate` subpath specifier and registry key.
pub const MIGRATE_SPECIFIER: &str = "vael:db/migrate";

/// The sorted named exports of `vael:db`, matching `db.esm.js`.
pub const EXPORTS: &[&str] = &[
    "DbError",
    "col",
    "defineDbProvider",
    "deleteFrom",
    "func",
    "insertInto",
    "listDbProviders",
    "open",
    "openSqlite",
    "registerDbProvider",
    "select",
    "sql",
    "table",
    "unregisterDbProvider",
    "update",
];

/// The sorted named exports of `vael:db/migrate`, matching `db_migrate.esm.js`.
pub const MIGRATE_EXPORTS: &[&str] = &[
    "DbError",
    "down",
    "flatten",
    "loadMigrations",
    "plan",
    "reconcile",
    "status",
    "up",
    "verify",
];

/// Factory expression `(function installVaelDb(host) { ... })` returning the
/// frozen `vael:db` module object.
pub const INSTALLER_SOURCE: &str = concat!("(\n", include_str!("db.js"), "\n)");

/// Factory expression `(function installVaelDbMigrate(host) { ... })`
/// returning the frozen `vael:db/migrate` module object.
pub const MIGRATE_INSTALLER_SOURCE: &str = concat!("(\n", include_str!("db_migrate.js"), "\n)");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:db")`.
pub const ESM_SOURCE: &str = include_str!("db.esm.js");

/// ECMAScript module source re-exporting `Vael.getBuiltInModule("vael:db/migrate")`.
pub const MIGRATE_ESM_SOURCE: &str = include_str!("db_migrate.esm.js");

/// Shared descriptor for `vael:db`.
pub const MODULE: BuiltinModule = BuiltinModule {
    specifier: SPECIFIER,
    exports: EXPORTS,
    backend: Backend::Ecmascript,
};

/// Shared descriptor for `vael:db/migrate`.
pub const MIGRATE_MODULE: BuiltinModule = BuiltinModule {
    specifier: MIGRATE_SPECIFIER,
    exports: MIGRATE_EXPORTS,
    backend: Backend::Ecmascript,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_are_sorted_unique_and_match_esm_wrappers() {
        let specs: &[(&str, &[&str], &str, &str)] = &[
            (SPECIFIER, EXPORTS, ESM_SOURCE, "db"),
            (
                MIGRATE_SPECIFIER,
                MIGRATE_EXPORTS,
                MIGRATE_ESM_SOURCE,
                "migrate",
            ),
        ];

        assert_eq!(EXPORTS.len(), 15);
        assert_eq!(MIGRATE_EXPORTS.len(), 9);
        assert!(INSTALLER_SOURCE.contains("function installVaelDb(host)"));
        assert!(MIGRATE_INSTALLER_SOURCE.contains("function installVaelDbMigrate(host)"));
        assert!(!INSTALLER_SOURCE.contains("Deno.core"));
        assert!(!MIGRATE_INSTALLER_SOURCE.contains("Deno.core"));

        for (specifier, exports, esm, var_name) in specs {
            for pair in exports.windows(2) {
                assert!(
                    pair[0] < pair[1],
                    "{specifier} EXPORTS not strictly sorted: {} >= {}",
                    pair[0],
                    pair[1]
                );
            }
            assert!(
                !esm.contains("export default"),
                "{specifier} must not have a default export"
            );
            for name in *exports {
                let binding = format!("export const {name} = {var_name}.{name};");
                assert!(
                    esm.contains(&binding),
                    "missing ESM binding in {specifier}: {binding}"
                );
            }
        }
    }
}
