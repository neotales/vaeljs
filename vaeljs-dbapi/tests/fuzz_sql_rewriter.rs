//! Deterministic property and fuzz tests for `vaeljs_dbapi::compile` across all 4 SQL dialects.

use vaeljs_dbapi::{Dialect, Param, Params, compile};

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }
}

const SENTINEL_VALUE: &str = "__SECRET_PARAM_VAL_918273__";

const SQL_SEEDS: &[&str] = &[
    "SELECT * FROM users WHERE id = @id AND name = @name",
    "SELECT * FROM users WHERE id = ? AND active = ?",
    "SELECT '@id', \"@name\", `col?`, [id?] FROM t WHERE x = @id",
    "SELECT 1 -- @id comment\n/* @name block */ WHERE x = @id",
    "SELECT $tag$hello @id ? $tag$ FROM t WHERE id = @id",
    "SELECT $$ @id $$ WHERE x = @id; DROP TABLE users;",
    "SELECT jsonb_col ? 'key', data @> '{}' FROM t WHERE id = @id",
    "SELECT * FROM t WHERE id = @id AND again = @id AND missing = @other",
    "SELECT * FROM t WHERE id = :id OR id = $1 OR id = ?1",
];

const SQL_TOKENS: &[&str] = &[
    "@id", "@name", "@missing", "?", "?1", ":id", "$1", "$tag$", "$$", "'", "''", "\"", "\"\"",
    "`", "[", "]", "--", "/*", "*/", ";", "\n", "\0", "@>", "<@", "?|", "?&", "\\",
];

fn mutate_sql(rng: &mut SplitMix64, base: &str) -> String {
    let mut bytes = base.as_bytes().to_vec();
    let ops = 1 + rng.gen_range(5);
    for _ in 0..ops {
        match rng.gen_range(4) {
            0 if !bytes.is_empty() => {
                let idx = rng.gen_range(bytes.len());
                bytes[idx] = (rng.next_u64() & 0xff) as u8;
            }
            1 => {
                let idx = rng.gen_range(bytes.len() + 1);
                let tok = SQL_TOKENS[rng.gen_range(SQL_TOKENS.len())].as_bytes();
                bytes.splice(idx..idx, tok.iter().copied());
            }
            2 if !bytes.is_empty() => {
                let start = rng.gen_range(bytes.len());
                let end = (start + 1 + rng.gen_range(10)).min(bytes.len());
                bytes.drain(start..end);
            }
            _ => {
                for _ in 0..rng.gen_range(16) {
                    bytes.push((rng.next_u64() & 0xff) as u8);
                }
            }
        }
        if bytes.len() > 2048 {
            bytes.truncate(2048);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn fuzz_sql_rewriter_all_dialects_no_panic_no_interpolation() {
    let mut rng = SplitMix64::new(0x5351_4c5f_4442_3037);
    let dialects = [
        Dialect::Sqlite,
        Dialect::Postgres,
        Dialect::MySql,
        Dialect::Mssql,
    ];

    let param_sets = [
        Params::none(),
        Params::positional([Param::I64(42), Param::Text(SENTINEL_VALUE.to_owned())]),
        Params::named([
            ("id", Param::I64(7)),
            ("name", Param::Text(SENTINEL_VALUE.to_owned())),
        ]),
    ];

    for i in 0..2_500 {
        let base = SQL_SEEDS[rng.gen_range(SQL_SEEDS.len())];
        let sql = mutate_sql(&mut rng, base);
        assert!(!sql.contains(SENTINEL_VALUE));

        let params = &param_sets[i % param_sets.len()];
        for &dialect in &dialects {
            match compile(&sql, params, dialect) {
                Ok(compiled) => {
                    assert!(
                        !compiled.sql().contains(SENTINEL_VALUE),
                        "parameter value must never be interpolated into rewritten SQL"
                    );
                    assert!(
                        !compiled.sql().as_bytes().contains(&0),
                        "NUL byte must never pass into compiled SQL"
                    );
                }
                Err(err) => {
                    let msg = err.to_string();
                    assert!(!msg.contains(SENTINEL_VALUE));
                }
            }
        }
    }
}
