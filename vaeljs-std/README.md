# vaeljs-std

Engine-neutral synchronous standard library cores for `vael:*` modules shared by V8 and QuickJS runtimes.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-std --features crypto,fs,template
```

All subsystems are opt-in (`default = []`). Enable only the module features your embedder needs (for example `--features archive,crypto,exec,fetch,fs,http,os,ssh,template`, or `--features crypto,os,template` on `wasm32`).

## What you can do 🔧

**Authenticated encryption, hashing, and Shamir secret sharing (`crypto` feature).** Seal and open NEO1 AES-256-GCM envelopes with associated data, hash with SHA-2 or BLAKE2/3, and split secrets over GF(256).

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

## Scope

`vaeljs-std` consolidates the pure, synchronous Rust backends for `vael:*` built-in modules shared by the V8 runtime (`vaeljs-core`) and the QuickJS runtime (`vaeljs-lite-core`):

* **Zero engine or async runtime dependencies:** Carries zero JavaScript engine crates (`v8`, `deno_core`, `deno_ast`, `rquickjs`), zero `tokio`, and zero `hyper`.
* **Fail-closed defaults:** Secret buffers use `Zeroizing` where applicable, error messages avoid echoing secrets or caller paths, and bounded readers/limits cap memory usage.
* **`wasm32` portable subset:** The `crypto`, `os`, and `template` features compile cleanly without OS socket or process dependencies (used by `vaeljs-playground-wasm` via `vaeljs-lite-core`). Features that require host processes, sockets, or native filesystem descriptors (`archive`, `exec`, `fetch`, `fs`, `ssh`) target native Unix/Windows hosts.

## Features

All module features are opt-in (`default = []`):

| Feature | Default | Module | Built-in Surface & What It Enables |
| --- | --- | --- | --- |
| `archive` | No | `vaeljs_std::archive` | `vael:archive` (`tar`, `tar.gz`, `tar.zst`, `zip`) with traversal and zip-bomb defense |
| `crypto` | No | `vaeljs_std::crypto` | `vael:crypto` (BLAKE2/3, SHA-2, HMAC, AES-GCM/CBC, HKDF, PBKDF2, scrypt, bcrypt, Shamir, NEO1) |
| `exec` | No | `vaeljs_std::exec` | `vael:exec` (argv-only process execution, `which`, advisory `FileLock`) |
| `fetch` | No | `vaeljs_std::fetch` | `vael:fetch` (SSRF-guarded synchronous HTTP fetch via `ureq` and atomic streaming download) |
| `fs` | No | `vaeljs_std::fs` | `vael:fs` and `vael:fs/acl` (fail-closed filesystem primitives, virtual FD table, ACL/xattr) |
| `http` | No | `vaeljs_std::http` | `vael:http` (`Router`, static file containment, `SetCookie`/`parse_cookies`, header/body policies) |
| `os` | No | `vaeljs_std::os` | `vael:os` and `vael:os/dirs` (OS release parsers, XDG dirs, `.NET SpecialFolder` mapping) |
| `ssh` | No | `vaeljs_std::ssh` | `vael:ssh` (host-key-pinned SSH `Connection::exec` and SFTP via `neotales-ssh`) |
| `template` | No | `vaeljs_std::template` | `vael:template` (Go `text/template` and deterministic Sprig via `neotales-gotmpl` / `neotales-sprig`) |
| `test-support` | No | — | Additive fault-injection hooks inside `crypto` and `ssh` when enabled; never enables `crypto` or `ssh` alone |

## Limitations

* **`ssh` transitive advisory (`RUSTSEC-2023-0071`):** Enabling the `ssh` feature pulls `neotales-ssh` -> `rsa 0.9.10`, which triggers `RUSTSEC-2023-0071` (Marvin Attack on RSA PKCS#1 v1.5 decryption). `vael:ssh` only signs authentication challenges and never performs RSA PKCS#1 v1.5 decryption; tracked for removal once upstream `neotales-ssh` migrates to `rsa >= 0.10`.
* **Synchronous only:** Every API blocks the calling thread. Async JS wrappers (`Promise` scheduling, Tokio I/O, Hyper server loops) live in the runtime crates (`vaeljs-core` / `vaeljs-lite-core`), not here.
* **Compile-time surface selection, not a sandbox:** Cargo features are additive across the dependency graph and select which backends are compiled in; runtime permission enforcement belongs to the host runtime.
* **Targeted `unsafe`:** The crate root uses `#![deny(unsafe_code)]`; `archive`, `crypto`, `fetch`, `http`, `ssh`, and `template` use `#![forbid(unsafe_code)]`, while `exec`, `fs`, and `os` contain audited platform-specific FFI (`kill`, ACLs/FDs, Windows version/folder APIs).

## Verification

```sh
cargo test -p vaeljs-std --all-features --all-targets
cargo clippy -p vaeljs-std --all-features --all-targets -- -D warnings
cargo doc -p vaeljs-std --all-features --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
