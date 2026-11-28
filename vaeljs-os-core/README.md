# vaeljs-os-core

Engine-neutral OS release metadata (`vael:os` v2 `release()`) and standard
directory resolution (`vael:os/dirs`, combining the XDG Base Directory
Specification and `.NET Environment.SpecialFolder`) shared by both the V8
runtime (`vaeljs-core`) and the QuickJS runtime (`vaeljs-lite-core`).

This crate has **zero** JavaScript engine dependencies (`deno_core`, `v8`, and
`rquickjs` are absent), **zero** `tokio`, and **zero** `hyper` dependencies.
On Linux and macOS it uses only the Rust standard library (`std`) with zero
`unsafe` code; on Windows it uses `windows-sys` solely for audited
`RtlGetVersion`, `GetProductInfo`, and `SHGetKnownFolderPath` FFI calls.

```sh
cargo test --offline -p vaeljs-os-core
cargo clippy --offline -p vaeljs-os-core --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --offline --no-deps -p vaeljs-os-core
cargo tree --offline -p vaeljs-os-core
```

## Public API

### `release` module (`vael:os` v2)

* `OsVariant` (`Desktop`, `Server`, `DomainController`, `Unknown`) with
  `as_str() -> &'static str` (`"desktop" | "server" | "domain-controller" | "unknown"`).
* `OsRelease { id, name, pretty_name, version, version_id, codename, build, edition, variant }`.
* `release() -> OsRelease`:
  * **Linux**: parses `/etc/os-release` (falling back to `/usr/lib/os-release`)
    and `/proc/sys/kernel/osrelease` via `parse_linux_os_release`.
  * **macOS**: parses `/System/Library/CoreServices/SystemVersion.plist` and
    checks `/System/Library/CoreServices/ServerVersion.plist` via
    `parse_macos_system_version_plist`.
  * **Windows**: queries `RtlGetVersion` and `GetProductInfo` and classifies
    via `classify_windows_release`.

### `dirs` module (`vael:os/dirs`)

* `XdgDirs { config_home, data_home, cache_home, state_home, runtime_dir, data_dirs, config_dirs }`.
* `DirEnv` & `DirPlatform` (`Linux`, `MacOs`, `Windows`) for deterministic,
  pure unit-testable directory resolution alongside real-host entrypoints:
  `home_dir`, `config_dir`, `data_dir`, `local_data_dir`, `cache_dir`,
  `state_dir`, `runtime_dir`, `temp_dir`, `desktop_dir`, `documents_dir`,
  `downloads_dir`, `pictures_dir`, `xdg_dirs`.
* `SpecialFolder` enum (`UserProfile`, `ApplicationData`,
  `LocalApplicationData`, `CommonApplicationData`, `Desktop`, `MyDocuments`,
  `Personal`, `Downloads`, `MyPictures`, `MyMusic`, `MyVideos`, `Templates`,
  `Fonts`, `ProgramFiles`, `ProgramFilesX86`, `System`, `Windows`, `Temp`) with
  `SpecialFolder::parse(&str)` and `special_folder(SpecialFolder)`.
