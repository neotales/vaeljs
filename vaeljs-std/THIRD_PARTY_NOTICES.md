# Third-party notices

`vaeljs-std` (`crypto` module) contains the engine-independent envelope, associated-data
construction, size policy, and core seal/open logic adapted from the
`vael:crypto` module in the NeoLiteJS project (`vaeljs-core/src/crypto.rs`),
and the GF(256) Shamir field and share encoding adapted from PLAB
`ShamirSecretSharing` and `neotales-crypto`. It also uses RustCrypto crates,
`bcrypt`, `getrandom`, `zeroize`, and `thiserror`.

## NeoLiteJS `neo:crypto`

Source: NeoLiteJS, `neojs-core/src/crypto.rs`.

Copyright (c) 2026 NeoTales contributors

Licensed under the MIT License:

```text
MIT License

Copyright (c) 2026 NeoTales contributors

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

## PLAB `ShamirSecretSharing` and rust-libraries `shamir`

Source: PLAB `dn/lib/crypto/Crypto/src/ShamirSecretSharing.cs` at revision
`79faf48ab85d23fcdbf64e29924ac0338841cb58`, released under the MIT License,
Copyright (c) Neotales and x0craft; and rust-libraries
`crypto/crypto/src/shamir.rs`, released under the MIT License, Copyright (c)
2026 Neotales.

`vaeljs_std::crypto::shamir` independently implements the same GF(256) field,
share encoding, and interpolation. It does not link, call, or vendor either
source. The field reduction polynomial `0x11b`, generator `0x03`, and one-based
share indexes are interoperability facts, not copied code. The upstream MIT terms
are reproduced here because the share format and algorithm were adapted from
those implementations.

```text
MIT License

Copyright (c) Neotales and x0craft, and Copyright (c) 2026 Neotales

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

## RustCrypto (`aes-gcm`, `cbc`, `aes`, `cipher`, `sha2`, `hmac`, `pbkdf2`) and `bcrypt` / `blowfish`

The crate's runtime dependencies `aes-gcm`, `cbc`, `aes`, `cipher`, `sha2`,
`hmac`, `pbkdf2`, `blowfish`, `getrandom`, `zeroize`, and `thiserror` are
dual-licensed under MIT OR Apache-2.0; `bcrypt` is MIT licensed. This workspace
uses the MIT terms. See the lockfile-pinned crate metadata for their full licence
texts.

## `vael:archive` XZ and bzip2 codecs (`tar.xz`, `tar.bz2`)

The `archive` feature links two pure-Rust compression crates, unmodified:

- `lzma-rust2` 0.26.1 (Apache-2.0, <https://github.com/hasenbanck/lzma-rust2>):
  streaming XZ/LZMA2 encoder and decoder (`XzWriter`/`XzReader`) for
  `.tar.xz`. Built with `default-features = false` plus `std`, `xz`, and
  `encoder`; the default `optimization` feature (handwritten assembly) stays
  off, and there are no C/`cc` dependencies (only the already-present `sha2`
  for XZ CRC checksums).
- `bzip2` 0.6.1 (MIT OR Apache-2.0, <https://github.com/trifectatechfoundation/bzip2-rs>)
  with its default `libbz2-rs-sys` 0.2.8 backend (bzip2-1.0.6 license,
  Trifecta Tech Foundation pure-Rust port of libbzip2, zero C/`cc`): streaming
  bzip2 encoder and multi-member decoder for `.tar.bz2` / `.tar.bz`. The
  optional C `bzip2-sys` backend is not enabled. `deny.toml` allows the
  `bzip2-1.0.6` identifier for this backend; see that file for the rationale.

Neither crate's source is vendored or modified. Their full license texts ship
with the crates.io packages at the lockfile-pinned versions above.

## `vael:keepass`

`vael:keepass` links `neotales-keepass` 0.0.0-alpha.6 (MIT, x0craft / Neotales) and the RustCrypto `argon2` crate, plus `quick-xml` (MIT). Their license terms are covered by the workspace notices; no additional license body is reproduced here.
