# Third-party notices

VaelJS itself is licensed under the MIT License. See [LICENSE.md](LICENSE.md). That file is packaged and installed beside this notice, so the link resolves inside a release archive and an installed data directory.

This file is the notice shipped with `vjs` and `vjs-lite`. It does not link to other repository paths. The source-tree notices, including the full copyright and permission texts summarized below, are published at:

- [`vaeljs-core/THIRD_PARTY_NOTICES.md`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-core/THIRD_PARTY_NOTICES.md)
- [`vaeljs-lite-core/THIRD_PARTY_NOTICES.md`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-lite-core/THIRD_PARTY_NOTICES.md)
- [`vaeljs-dbapi/THIRD_PARTY_NOTICES.md`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-dbapi/THIRD_PARTY_NOTICES.md)

## rquickjs and QuickJS-NG

`vjs-lite` links two MIT-licensed components. Their copyright and permission notices are copied here so a binary distribution does not depend on the source tree. The text matches [`vaeljs-lite-core/THIRD_PARTY_NOTICES.md`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-lite-core/THIRD_PARTY_NOTICES.md).

`vaeljs-lite-core` records that NeoLiteJS was a design reference for embedding QuickJS and that no source from that repository was copied into the lite crate. Shared module-policy code comes from this repository's own MIT-licensed `vaeljs-core`.

### rquickjs 0.15.0 (VaelJS fork 0.0.0-alpha.0)

Source: [`rquickjs` at `65683b3`](https://github.com/DelSkayn/rquickjs/tree/65683b3eb73a1818287357ddf2c3fddd23d281d4),
forked in [vaelworks/vaeljs-quickjs](https://github.com/vaelworks/vaeljs-quickjs)
and published as `vaeljs-rquickjs-core` 0.0.0-alpha.0 and `vaeljs-quickjs-sys` 0.0.0-alpha.0.

Copyright (c) 2020 Mees Delzenne
Copyright (c) 2025 Rquickjs Contributors

Licensed under the MIT License:

```text
MIT License

Copyright (c) 2020 Mees Delzenne
Copyright (c) 2025 Rquickjs Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### QuickJS-NG 0.18.0

Source: <https://github.com/quickjs-ng/quickjs>, vendored by `rquickjs-sys`
0.15.0 and patched in `vaeljs-quickjs-sys` 0.0.0-alpha.0.

Copyright (c) 2017-2026 Fabrice Bellard
Copyright (c) 2017-2024 Charlie Gordon
Copyright (c) 2023-2026 Ben Noordhuis
Copyright (c) 2023-2026 Saúl Ibarra Corretgé

Licensed under the MIT License:

```text
The MIT License (MIT)

Copyright (c) 2017-2026 Fabrice Bellard
Copyright (c) 2017-2024 Charlie Gordon
Copyright (c) 2023-2026 Ben Noordhuis
Copyright (c) 2023-2026 Saúl Ibarra Corretgé

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## `vaeljs-core` and `vaeljs-dbapi`

These tables are the inventory of third-party components recorded for `vaeljs-core` and `vaeljs-dbapi`. Copyright lines and the full permission notices are in the canonical files linked above. Release binaries do not include dev-only or test-only rows.

`vaeljs-core`:

| Component | Version | License | How it is included |
| --- | --- | --- | --- |
| NeoLiteJS `neo:crypto` and `neo:age` | adapted source | MIT | Adapted into `vaeljs-core`. Copyright (c) 2026 NeoTales contributors. |
| NeoLiteJS `neo:assert` | `bafa9bc14cfbdbc50d64b3c68d63d1fceb2b8afa` | MIT | Adapted into `vaeljs-core`. Copyright (c) 2026 NeoTales contributors. |
| NeoLiteJS `neo:test` | `bafa9bc14cfbdbc50d64b3c68d63d1fceb2b8afa` | MIT | Adapted into `vaeljs-core`. Copyright (c) 2026 NeoTales contributors. |
| PLAB `ShamirSecretSharing` and rust-libraries `shamir` | `79faf48ab85d23fcdbf64e29924ac0338841cb58`; 2026 rust-libraries | MIT | Algorithm adapted in `vaeljs-core`. Neither source is linked or vendored. |
| `neotales-age` | 0.0.0-alpha.1 | MIT | Linked, unmodified. Copyright (c) 2026 Neotales and x0craft. |
| `neotales-ssh` | 0.0.0-alpha.1 | MIT | Linked, unmodified. Copyright (c) 2026 Neotales and x0craft. |
| `sha2` | 0.11.1 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `semver` | 1.0.28 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `serde` | 1.0.229 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `pbkdf2` | 0.13.0 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `bcrypt` | 0.19.3 | MIT | Linked, unmodified. Copyright (c) 2020 Vincent Prouillet. |
| `blowfish` | 0.10.0 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `aes-gcm` | 0.10.3 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `cbc` | 0.2.1 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `aes` | 0.9.4 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `cipher` | 0.5.2 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| `uuid` | 1.26.1 | MIT OR Apache-2.0 (MIT used) | Linked, unmodified. |
| NeoLiteJS `neo:path` and `@neotales/path` | `bafa9bc14cfbdbc50d64b3c68d63d1fceb2b8afa`; `@neotales/path` `c7e88644f45a78f65bf639c9d365bb9eff21bcfe` | MIT | Adapted into `vaeljs-core`. |
| `ureq` | 2.12.1 | MIT OR Apache-2.0 | Linked, unmodified, for HTTPS module loading. |
| `rustls` | 0.23.46 | Apache-2.0 OR ISC OR MIT | Linked, unmodified, for HTTPS module loading. |
| `rustls-webpki` | 0.103.17 | ISC | Linked, unmodified, for HTTPS module loading. |
| `webpki-roots` | 0.26.11 | CDLA-Permissive-2.0 | Linked, unmodified. Supplies bundled Mozilla root certificates as data. |
| `httpdate` | 1.0.3 | MIT OR Apache-2.0 | Linked, unmodified, for HTTP date parsing. |
| JSR test fixtures `@neotales/chars` and `@neotales/slices` | captured test fixtures | MIT | Test fixtures only. Not linked into release binaries. |
| `unicode-general-category` | 1.1.0 | Apache-2.0 | Linked by `vaeljs-builtins` for Unicode 16.0 General_Category tables. |

Both binaries also link the `vaeljs-std` `archive` codecs below (full notices in [`vaeljs-std/THIRD_PARTY_NOTICES.md`](https://github.com/vaelworks/vaeljs/blob/dev/vaeljs-std/THIRD_PARTY_NOTICES.md)):

| Component | Version | License | How it is included |
| --- | --- | --- | --- |
| `lzma-rust2` | 0.26.1 | Apache-2.0 | Linked, unmodified, by `vaeljs-std` (`archive` feature) for pure-Rust XZ/LZMA2 `.tar.xz` streaming; the default `optimization` feature stays off. |
| `bzip2` | 0.6.1 | MIT OR Apache-2.0 | Linked, unmodified, by `vaeljs-std` (`archive` feature) for `.tar.bz2` streaming via its default pure-Rust backend. |
| `libbz2-rs-sys` | 0.2.8 | bzip2-1.0.6 | Linked, unmodified, as the `bzip2` default backend (pure-Rust libbzip2 port, zero C); the C `bzip2-sys` backend is not enabled. |

`vaeljs-dbapi`:

| Component | Version | License | How it is included |
| --- | --- | --- | --- |
| `neotales-dbapi` | 0.0.0-alpha.0 | MIT | Linked by `vaeljs-dbapi`. No third-party source is copied into that crate. |
| `neotales-dbapi-sqlite` | 0.0.0-alpha.0 | MIT | Linked by `vaeljs-dbapi`. |
| `serde_json` | 1.0 | MIT OR Apache-2.0 | Linked by `vaeljs-dbapi`. |
| `tokio` | 1 | MIT | Dev-dependency only. Not linked into release binaries. |
| `tempfile` | 3 | MIT OR Apache-2.0 | Dev-dependency only. Not linked into release binaries. |

The SQLite provider's transitive graph is permissive: MIT, Apache-2.0, Unicode-3.0, Unlicense OR MIT, and Zlib. `cargo tree -p vaeljs-dbapi --format '{p} :: {l}'` is the check recorded for that list.

## Mozilla Public License 2.0 (MPL-2.0) Notices & Source Code Availability

This section is the notice required by [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/) Sections 3.1 and 3.2 for Covered Software distributed with VaelJS.

The Covered Software listed below is unmodified upstream crates, used under MPL-2.0. VaelJS does not modify their source, does not vendor a copy, and does not remove or alter their license notices. The license text is <https://mozilla.org/MPL/2.0/>.

You can obtain the Source Code Form of each unmodified crate, at no charge and at no more than the cost of distribution, from the original upstream repository and from the crates.io package page for the exact version linked below.

| Crate | Version | License | How it is included | Upstream source | crates.io |
| --- | --- | --- | --- | --- | --- |
| `selectors` | 0.41.0 | MPL-2.0 | Unmodified transitive dependency of `dom_query` 0.30.0 in `vaeljs-std` | <https://github.com/servo/stylo> | <https://crates.io/crates/selectors/0.41.0> |
| `cssparser` | 0.38.0 | MPL-2.0 | Unmodified transitive dependency of `dom_query` 0.30.0 in `vaeljs-std` | <https://github.com/servo/rust-cssparser> | <https://crates.io/crates/cssparser/0.38.0> |
| `cssparser-macros` | 0.7.1 | MPL-2.0 | Unmodified proc-macro build dependency of `cssparser` 0.38.0 | <https://github.com/servo/rust-cssparser> | <https://crates.io/crates/cssparser-macros/0.7.1> |
| `dtoa-short` | 0.3.5 | MPL-2.0 | Unmodified transitive dependency of `cssparser` 0.38.0 | <https://github.com/upsuper/dtoa-short> | <https://crates.io/crates/dtoa-short/0.3.5> |
| `cooked-waker` | 5.0.0 | MPL-2.0 | Unmodified transitive `[dependencies]` entry of `deno_core` 0.414.0. See the note below. Absent from `vaeljs-lite` and `vaeljs-lite-core`. | <https://github.com/Lucretiel/cooked-waker> | <https://crates.io/crates/cooked-waker/5.0.0> |

`cooked-waker` 5.0.0 is a `#![no_std]` generic-trait crate. It defines no crate-level linker roots (`#[link]` or `extern "C"` symbols). Upstream `deno_core` 0.414.0 references it only in unit tests (`runtime/tests/misc.rs`), not in library code that the `vjs` binary links. `cargo tree --locked --all-features -i cooked-waker` matches no package for `vaeljs-lite` or `vaeljs-lite-core`, so no optional feature of either crate can pull it in. Release builds verify zero `cooked_waker` / `cooked-waker` strings or symbols in Unix `vjs` and `vjs-lite` (`strings` and `nm`), and zero ASCII/UTF-8 or UTF-16LE occurrences of those names in Windows `vjs.exe` and `vjs-lite.exe`.

`deny.toml` bans any other MPL-2.0 crate. These five exact versions are the only exceptions.
