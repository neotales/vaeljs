# vaeljs-std

Engine-neutral synchronous standard library cores for `vael:*` modules shared by the V8 (`vaeljs-core`) and QuickJS (`vaeljs-lite-core`) runtimes.

Carries zero JavaScript engine (`v8`, `deno_core`, `rquickjs`), `tokio`, or `hyper` dependencies.

## Features

All module features are opt-in (`default = []`):

| Feature | Module | Built-in Surface |
| --- | --- | --- |
| `archive` | `vaeljs_std::archive` | `vael:archive` (`tar`, `tar.gz`, `tar.zst`, `zip`) |
| `crypto` | `vaeljs_std::crypto` | `vael:crypto` (BLAKE2/3, SHA-2, HMAC, ciphers, KDFs, bcrypt, Shamir, NEO1) |
| `exec` | `vaeljs_std::exec` | `vael:exec` (argv-only process execution, `which`, file locks) |
| `fetch` | `vaeljs_std::fetch` | `vael:fetch` (SSRF-guarded sync HTTP fetch and streaming download) |
| `fs` | `vaeljs_std::fs` | `vael:fs`, `vael:fs/acl` |
| `http` | `vaeljs_std::http` | `vael:http` (router, static files, cookies, policy) |
| `os` | `vaeljs_std::os` | `vael:os`, `vael:os/dirs` |
| `ssh` | `vaeljs_std::ssh` | `vael:ssh` (SSH command execution and SFTP) |
| `template` | `vaeljs_std::template` | `vael:template` (Go `text/template` and deterministic Sprig) |
| `test-support` | — | Purely additive test hooks inside `crypto` and `ssh` when enabled |

## Verification

```bash
cargo test --offline -p vaeljs-std --all-features
cargo clippy --offline -p vaeljs-std --all-features --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --offline --no-deps -p vaeljs-std --all-features
```
