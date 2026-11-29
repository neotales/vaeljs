#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_dbapi::{Dialect, Param, Params, compile};

const SENTINEL: &str = "__FUZZ_PARAM_VALUE__";

fuzz_target!(|data: &[u8]| {
    let Ok(sql) = std::str::from_utf8(data) else {
        return;
    };
    if sql.contains(SENTINEL) {
        return;
    }

    let named = Params::named([
        ("id", Param::I64(1)),
        ("name", Param::Text(SENTINEL.to_owned())),
    ]);
    let pos = Params::positional([Param::Text(SENTINEL.to_owned())]);

    for dialect in [
        Dialect::Sqlite,
        Dialect::Postgres,
        Dialect::MySql,
        Dialect::Mssql,
    ] {
        for params in [&named, &pos] {
            if let Ok(compiled) = compile(sql, params, dialect) {
                assert!(!compiled.sql().contains(SENTINEL));
            }
        }
    }
});
