# vaeljs-std

Engine-neutral synchronous standard library cores for `vael:*` modules shared by V8 and QuickJS runtimes.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-std --features crypto,fs,template
```

All subsystems are opt-in (`default = []`). Enable only the module features your embedder needs (for example `--features archive,crypto,exec,fetch,fs,http,os,ssh,template`, or `--features crypto,os,template` on `wasm32`).

## What you can do 🔧

**Authenticated encryption, hashing, and Shamir secret sharing (`crypto` feature).** Seal and open NEO1 AES-256-GCM envelopes with associated data, hash with SHA-2 or BLAKE2/3, and split secrets over GF(256). Incremental and one-shot HMAC also accept SHA-1 for legacy interoperability; unkeyed SHA-1 and SHA-1 KDFs are not enabled by that support.

```rust
use vaeljs_std::crypto::envelope::{CryptoLimits, decrypt, encrypt, generate_envelope_key};
use vaeljs_std::crypto::hash::{HashAlgorithm, OutputEncoding, digest};
use vaeljs_std::crypto::shamir::{shamir_combine, shamir_split};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let key = generate_envelope_key()?;
    let envelope = encrypt(&key, b"hello vael".to_vec(), b"ctx", CryptoLimits::default())?;
    assert_eq!(
        decrypt(&key, envelope, b"ctx", CryptoLimits::default())?,
        b"hello vael"
    );

    let hex = digest(HashAlgorithm::Sha256, b"abc", OutputEncoding::Hex)?;
    assert_eq!(
        hex,
        b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let shares = shamir_split(b"secret", 2, 3)?;
    assert_eq!(&*shamir_combine(&shares[..2])?, b"secret");
    Ok(())
}
```

**Drive a native interactive shell (`repl` feature).** `vaeljs_std::repl` generally owns the single-owner-thread terminal controller, raw/cooked/batch modes, line editor and VT decoder, bracketed paste, reverse search, getter-free completion UI, bounded XDG history, `.help`/`.exit`/`.clear`/`.break`/`.editor`/`.load`/`.save`/`.modules`, and source transcript. It uses no JavaScript engine or async runtime; both CLIs pass a fallible session factory. History is plaintext JSONL under `$XDG_STATE_HOME/vaeljs/repl_history` (private directories/files, lock/merge/atomic replace, 1,000 entries/1 MiB), disabled by `--no-history` or `VAEL_REPL_HISTORY=""`. A hard interrupt prints `Interrupted; session reset.` and recreates the realm; batch mode never reads or writes disk history.

```rust
use std::path::Path;
use vaeljs_std::os::dirs::{DirEnv, DirPlatform};
use vaeljs_std::repl::{HistoryChoice, resolve_history_path};

let env = DirEnv::mock(DirPlatform::Linux).with_var("XDG_STATE_HOME", "/state");
assert_eq!(
    resolve_history_path(&env, &HistoryChoice::Default, Path::new("/work")),
    Some("/state/vaeljs/repl_history".into())
);
assert_eq!(
    resolve_history_path(&env, &HistoryChoice::Disabled, Path::new("/work")),
    None
);
```

**Bounded Go `text/template` and Sprig rendering (`template` feature).** Compile once and render with finite source, nesting, output, and iteration limits plus optional HTML auto-escaping or hermetic mode.

```rust
use serde_json::json;
use vaeljs_std::template::{CompiledTemplate, TemplateError, TemplateOptions, render};

fn main() -> Result<(), TemplateError> {
    let compiled = CompiledTemplate::compile("Hi {{ .user | upper }}!", &TemplateOptions::default())?;
    assert_eq!(compiled.render(&json!({ "user": "ada" }))?, "Hi ADA!");

    let options = TemplateOptions {
        html_escape: true,
        ..TemplateOptions::default()
    };
    let out = render(
        "<p>{{ .msg }}</p>{{ .trusted | safeHtml }}",
        &json!({ "msg": "<b>hi</b>", "trusted": "<em>ok</em>" }),
        &options,
    )?;
    assert_eq!(out, "<p>&lt;b&gt;hi&lt;/b&gt;</p><em>ok</em>");
    Ok(())
}
```

**Fail-closed synchronous filesystem operations (`fs` feature).** Reject empty or NUL-containing paths up front, read with explicit `max_bytes` ceilings, and commit atomic writes via sibling temporary files.

```rust,no_run
use vaeljs_std::fs::{
    AtomicWriteOptions, FsErrorCode, ReadOptions, read_text_file, remove, RemoveOptions,
    write_file_atomic,
};

fn main() -> Result<(), vaeljs_std::fs::FsError> {
    let path = std::env::temp_dir().join("vaeljs-std-example.txt");
    write_file_atomic(&path, b"hello vael:fs", AtomicWriteOptions::default())?;

    let text = read_text_file(&path, ReadOptions { max_bytes: Some(1024) })?;
    assert_eq!(text, "hello vael:fs");
    remove(&path, RemoveOptions::default())?;

    let err = read_text_file("", ReadOptions::default()).unwrap_err();
    assert_eq!(err.code(), FsErrorCode::InvalidPath);
    Ok(())
}
```

**Cancellable, host-key-pinned SSH execution (`ssh` feature).** Require explicit `HostTrust` (`host_key` or `known_hosts`), connect with `connect_with_cancel`, execute bounded commands via `Connection::exec`, and handle `SshErrorCode::Busy` and fatal transport states cleanly.

```rust,no_run
use std::sync::atomic::AtomicBool;
use vaeljs_std::ssh::{
    AuthConfig, ConnectOptions, HostTrust, SshError, SshErrorCode, Zeroizing, connect_with_cancel,
};

fn run_remote_command(
    host_key_blob: &[u8],
    password: &str,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, SshError> {
    let trust = HostTrust::host_key(host_key_blob)?;
    let auth = AuthConfig::Password(Zeroizing::new(password.to_owned()));
    let options = ConnectOptions::new("127.0.0.1", 22, "deploy", auth, trust);

    let mut conn = connect_with_cancel(options, cancelled)?;
    let output = match conn.exec(b"uname -a") {
        Ok(output) => output,
        Err(err) if err.code() == SshErrorCode::Busy => {
            // Another operation is already in flight; caller owns concurrency/cleanup.
            conn.close();
            return Err(err);
        }
        Err(err) => return Err(err),
    };
    conn.close();
    Ok(output.stdout)
}
```

**S3 object storage (`s3` feature).** A synchronous, engine-neutral S3 client core in `vaeljs_std::s3` (pure SigV4 over `ureq`, shared `vael:fetch` SSRF guard, strict bucket/header/version validation, bounded XML with strict escaping, HTTP-200 embedded-error detection, conditional multipart writes evaluated at completion, and best-effort `AbortMultipartUpload` cleanup on every failure path). Both runtimes expose it as `vael:s3` with async forms, `*Sync` counterparts, a native-handle incremental `stream()`, a part-flushing multipart `writer()`, and sync/async credential providers. `S3Client.fromEnv()` reads exclusively from the runtime's configured env store.

## Scope

`vaeljs-std` consolidates the pure, synchronous Rust backends for `vael:*` built-in modules shared by the V8 runtime (`vaeljs-core`) and the QuickJS runtime (`vaeljs-lite-core`):

* **Zero engine or async runtime dependencies:** Carries zero JavaScript engine crates (`v8`, `deno_core`, `deno_ast`, `rquickjs`), zero `tokio`, and zero `hyper`.
* **Fail-closed defaults:** Secret buffers use `Zeroizing` where applicable, error messages avoid echoing secrets or caller paths, and bounded readers/limits cap memory usage.
* **`wasm32` portable subset:** The `crypto`, `darwin-plist`, `dotenv`, `env` (in-memory store, no command substitution), `html`, `os` (dirs/pure parsers), `template`, and `win32-pe` features compile cleanly without OS socket or process dependencies (used by `vaeljs-playground-wasm` via `vaeljs-lite-core`). Features that require host processes, sockets, OS services/keyrings/registries, or native filesystem descriptors (`archive`, `darwin`, `exec`, `fetch`, `freebsd`, `fs`, `keepass`, `linux`, `otel`, `platform-facades`, `s3`, `ssh`, `unix`, `win32`) target native Unix/Windows hosts.

## Features

All module features are opt-in (`default = []`):

| Feature | Default | Module | Built-in Surface & What It Enables |
| --- | --- | --- | --- |
| `archive` | No | `vaeljs_std::archive` | `vael:archive` (`tar`, `tar.gz`, `tar.zst`, `tar.xz`, `tar.bz2`, `zip`) with traversal and zip-bomb defense |
| `crypto` | No | `vaeljs_std::crypto` | `vael:crypto` (BLAKE2/3, SHA-2, HMAC, AES-GCM/CBC, HKDF, PBKDF2, scrypt, bcrypt, Shamir, NEO1) |
| `darwin-plist` | No | `vaeljs_std::darwin::plist` | `vael:darwin/plist` (pure-Rust XML and binary `bplist00` property list codec; Wasm-compatible) |
| `darwin` | No | `vaeljs_std::darwin` | `vael:darwin/{keychain,launchd,plist}` (macOS Keychain, `launchd`, property lists) |
| `dotenv` | No | `vaeljs_std::dotenv` | `vael:dotenv` (pure zero-I/O dotenv parser, source-preserving `DotenvDocument`, expansion; Wasm-compatible) |
| `config` | No | `vaeljs_std::config` | `vael:config` core (structured-node wire protocol, layered merge/provenance/secret marking over `neotales-config`; provider sub-features `config-env`, `config-dotenv`, `config-json`, `config-jsonc`, `config-toml`, `config-yaml`, and native-only `config-keepass` forwarded by the engines) |
| `env` | No | `vaeljs_std::env` | `vael:os/env` (env store, `PATH`, Bash/Win32 expansion, `EnvDiff`; Wasm-compatible store without `$(cmd)`) |
| `exec` | No | `vaeljs_std::exec` | `vael:exec` (argv-only process execution, quote-aware `split_command_line`, `vael:exec/script` via `neotales-exec-script`, 13 `vael:exec/<runner>` builders via `vaeljs_std::exec::runners`, `which`, advisory `FileLock`) |
| `fetch` | No | `vaeljs_std::fetch` | `vael:fetch` (SSRF-guarded synchronous HTTP fetch via `ureq` and atomic streaming download) |
| `s3` | No | `vaeljs_std::s3` | `vael:s3` (sync SigV4 S3 core over `ureq`: smart addressing, bounded XML, checksums, multipart with abort cleanup, presign, live streaming reads) |
| `otel` | No | `vaeljs_std::otel` | `vael:otel` (native-only OTLP/HTTP exporter core: strict config/env policy, protobuf/JSON codecs, gzip, guarded transport/retries, bounded worker; zero engine deps) |
| `freebsd` | No | `vaeljs_std::freebsd` | `vael:freebsd/{jails,rc}` (FreeBSD jail introspection and `rc.d`/`sysrc`) |
| `fs` | No | `vaeljs_std::fs` | `vael:fs` and `vael:fs/acl` (fail-closed filesystem primitives, virtual FD table, ACL/xattr) |
| `html` | No | `vaeljs_std::html` | `vael:html` (synchronous HTML5 parser, CSS selector queries, DOM manipulation; Wasm-compatible) |
| `http` | No | `vaeljs_std::http` | `vael:http` (`Router`, static file containment, `SetCookie`/`parse_cookies`, header/body policies) |
| `keepass` | No | `vaeljs_std::keepass` | `vael:keepass` (KDBX 4.1 read/write, Argon2id/AES-256/GZip recommended writes, redacted snapshots, OTP, merge; native only) |
| `linux` | No | `vaeljs_std::linux` | `vael:linux/{keyring,libsecret,mounts,systemd}` (Linux kernel keyctl, Secret Service, mounts, systemd) |
| `os` | No | `vaeljs_std::os` | `vael:os/{dirs,release,user,signals,sysinfo,proc}` (XDG/SpecialFolder dirs, release, user, signals, sysinfo, proc) |
| `platform-facades` | No | `vaeljs_std::os_facades` | `vael:os/{keyring,service}` (cross-platform OS credential keyring and service facades) |
| `ssh` | No | `vaeljs_std::ssh` | `vael:ssh` (host-key-pinned SSH `Connection::exec` and SFTP via `neotales-ssh`) |
| `template` | No | `vaeljs_std::template` | `vael:template` (Go `text/template` and deterministic Sprig via `neotales-gotmpl` / `neotales-sprig`) |
| `unix` | No | `vaeljs_std::unix` | `vael:unix/{rlimit,signals,user}` (POSIX user/group/umask, signals, and `rlimit`) |
| `win32-pe` | No | `vaeljs_std::win32::pe` | `vael:win32/pe` (pure-Rust PE `VS_VERSIONINFO` resource byte parser; Wasm-compatible) |
| `win32` | No | `vaeljs_std::win32` | `vael:win32/*` (8 modules: Credential Manager, Registry, Env, PE Verify, Accounts, Shortcuts, SCM, Scheduler) |
| `test-support` | No | — | Additive fault-injection hooks inside `crypto` and `ssh` when enabled; never enables `crypto` or `ssh` alone |

## Limitations

* **Synchronous only:** Every API blocks the calling thread. Async JS wrappers (`Promise` scheduling, Tokio I/O, Hyper server loops) live in the runtime crates (`vaeljs-core` / `vaeljs-lite-core`), not here. `vael:config` reload/watch is a post-alpha.19 follow-up; snapshots are immutable once loaded.
* **Compile-time surface selection, not a sandbox:** Cargo features are additive across the dependency graph and select which backends are compiled in; runtime permission enforcement belongs to the host runtime.
* **Targeted `unsafe`:** The crate root uses `#![deny(unsafe_code)]`; `archive`, `crypto`, `darwin`, `darwin-plist`, `dotenv`, `fetch`, `freebsd`, `html`, `http`, `otel`, `platform-facades`, `ssh`, `template`, and `win32-pe` use `#[forbid(unsafe_code)]`, while `exec`, `fs`, `linux`, `os`, `unix`, and `win32` contain audited platform-specific FFI. The `env` module is the narrow exception on native targets: only `env::process::{set, remove}` carry `#[allow(unsafe_code)]` for POSIX/native `std::env::{set_var, remove_var}`, under a documented single-threaded / no-concurrent-process-env-access precondition; on `wasm32` those writers are compiled out and `env` restores `#[forbid(unsafe_code)]`.

## Verification

```sh
cargo test -p vaeljs-std --all-features --all-targets
cargo clippy -p vaeljs-std --all-features --all-targets -- -D warnings
cargo doc -p vaeljs-std --all-features --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
