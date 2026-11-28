# vaeljs-archive-core

Engine-neutral, hardened archive core for the `vael:archive` module (`tar`,
`tar.gz`, `tar.zst`, `zip`), shared by both the V8 runtime (`vaeljs-core`) and
the QuickJS runtime (`vaeljs-lite-core`).

This crate uses `#![forbid(unsafe_code)]`, has zero JavaScript engine
dependencies (`deno_core`, `v8`, `rquickjs` are absent), zero Tokio/Hyper
dependencies, and zero `tar` crate dependencies.

```sh
cargo test --offline -p vaeljs-archive-core
cargo clippy --offline -p vaeljs-archive-core --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --offline --no-deps -p vaeljs-archive-core
cargo tree --offline -p vaeljs-archive-core
```

## Formats & Operations

* **Formats (`ArchiveFormat`)**: `Tar` (`tar`), `TarGz` (`tar.gz`, `tgz`),
  `TarZst` (`tar.zst`, `tzst`), `Zip` (`zip`) with magic-byte and path detection.
* **In-memory API**: `pack_bytes`, `unpack_bytes` (USTAR + PAX long paths >100
  bytes for TAR; Stored + Deflate + CRC-32 + Zip64 fallback for ZIP).
* **Filesystem API**: `list_file`, `read_entry_file`, `extract_file`,
  `create_file` (atomic sibling temp write + rename/hard-link commit).

## Security Guarantees

* **Path hardening**: rejects `..` traversal, absolute paths, backslashes (`\`),
  Windows drive prefixes, UNC paths, NUL/control bytes, and Windows reserved
  device names (`CON`, `NUL`, `COM1..9`, `LPT1..9`).
* **Special entry rejection**: blocks symlinks, hardlinks, FIFOs, sockets,
  char/block devices, and ZIP Unix symlink external attributes (`0o120000`).
* **Pre-allocation bomb defense**: streams payloads in bounded 64 KiB chunks;
  truncated huge-size headers allocate negligible memory.
* **Compression bomb defense**: monitors decompression ratios across `tar.gz`,
  `tar.zst`, and `zip` (`Deflate`) streams once output crosses 1 MiB and aborts
  immediately with `VAEL_ARCHIVE_ZIP_BOMB_DETECTED`.
* **Extraction filesystem safety**: verifies every directory component via
  `symlink_metadata` + canonical containment inside `dest_dir`, opens extracted
  files with `O_NOFOLLOW` (Unix) / `FILE_FLAG_OPEN_REPARSE_POINT` (Windows),
  strips setuid/setgid/sticky bits, and uses `create_new(true)` when
  `overwrite` is `false`.
