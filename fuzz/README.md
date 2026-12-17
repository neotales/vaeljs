# VaelJS Parser Fuzz Targets

Standalone `cargo-fuzz` (`libfuzzer-sys`) targets covering 11 security-critical
parsers and validators, excluded from the root Cargo workspace so stable builds
and the root `Cargo.lock` remain untouched.

## Targets

1. `jsonc` — `vaeljs-manifest` JSONC comment/trailing-comma parser, `Manifest::parse`, and specifier normalization.
2. `archives` — `vaeljs-std` (`archive`) format detection and `unpack_bytes` (`tar`, `tar.gz`, `tar.zst`, `zip`) with `ArchiveLimits`.
3. `semver_exports` — `vaeljs-npm` SemVer (`NpmVersion`, `NpmRange`, `VersionConstraint`, `NpmSpecifier`) and `package.json` `exports` resolution.
4. `npmrc` — `vaeljs-npm` `.npmrc` parsing (`parse` and untrusted `parse_project` isolation).
5. `jsr_url` — `vaeljs-remote` JSR specifiers/metadata, `github_url`, and HTTPS URL validation.
6. `http_router_cookies` — `vaeljs-std` (`http`) `Router`, `Cookie` parsing, and `Set-Cookie` validation/formatting.
7. `sql_rewriter` — `vaeljs-dbapi` `compile` across SQLite, PostgreSQL, MySQL, and MSSQL dialects.
8. `templates` — `vaeljs-std` (`template`) template compilation/rendering and HTML5 contextual auto-escaping.
9. `crypto_envelopes` — `vaeljs-std` (`crypto`) NEO1 envelopes, AES-GCM/CBC ciphers, Shamir combine, BLAKE, HKDF, scrypt, and bcrypt validation.
10. `fuzz_fmt_ansi_parsers` — FMT-32 printf format parser, ANSI strip/control scanner, and bounded bytes/duration helper invariants.
11. `fuzz_strings_fold` — STRINGS-09 differential checks of `equal_fold`, `starts_with_fold`, `ends_with_fold`, `trim`, and `index_of_fold`/`last_index_of_fold` against reference simple case folding.

## Running with Nightly `cargo-fuzz`

```bash
cargo +nightly fuzz run jsonc -- -max_total_time=60
```

Deterministic regression/property fuzz suites for all 9 targets also run on
stable Rust via `cargo test --offline --locked`.
