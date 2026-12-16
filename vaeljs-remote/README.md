# vaeljs-remote

Engine-independent HTTPS transport, global cache, GitHub normalization, and JSR resolver for `vaeljs`.

By [NeoTales](https://github.com/neotales) and [x0craft](https://github.com/x0craft).

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/vaelworks/vaeljs)

<!-- badges: crates.io, docs.rs, CI. Add once the crate name and first version exist. -->

## Install 📦

```sh
cargo add vaeljs-remote
```

For offline cache reads, URL/GitHub normalization, and offline JSR resolution with zero HTTP or TLS dependencies:

```sh
cargo add vaeljs-remote --no-default-features
```

## What you can do 🔧

**Normalize GitHub specifiers and perform lock-free offline cache lookups.** Reject non-HTTPS URLs and inspect cached entries without taking write locks.

```rust,no_run
use url::Url;
use vaeljs_remote::{Cache, RemoteError, github_url};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cache_dir = std::env::temp_dir().join("vaeljs-remote-cache");
    let cache = Cache::new(&cache_dir);

    let url = github_url("gh:owner/repo@v1.0.0/mod.ts").expect("gh specifier")?;
    assert_eq!(cache.load_offline(&url)?, None);

    let insecure = Url::parse("http://example.test/mod.ts").unwrap();
    assert!(matches!(
        cache.load_offline(&insecure),
        Err(RemoteError::UnsupportedScheme { .. })
    ));
    Ok(())
}
```

**Parse `jsr:` specifiers and resolve verified package entrypoints.** Select versions under JSR's SemVer rules, bind `<version>_meta.json` to the selected `PackageVersion`, and resolve export targets.

```rust
use vaeljs_remote::jsr::{
    PackageMetadata, PackageVersion, Specifier, VersionMetadata, resolve_module,
};

fn main() -> Result<(), vaeljs_remote::jsr::Error> {
    let spec = Specifier::parse("jsr:@std/path@1.0/join")?;
    let pkg_meta = PackageMetadata::parse(
        r#"{ "scope": "std", "name": "path", "versions": { "1.0.8": { "yanked": false } } }"#,
    )?;
    let selected = pkg_meta.select(&spec.constraint)?;
    let ver_meta = VersionMetadata::parse(
        r#"{
            "manifest": {
                "/join.ts": {
                    "size": 12,
                    "checksum": "sha256-0000000000000000000000000000000000000000000000000000000000000000"
                }
            },
            "exports": { "./join": "./join.ts" }
        }"#,
        PackageVersion {
            package: spec.package.clone(),
            version: selected.version,
        },
    )?;

    let resolved = resolve_module(&spec, &pkg_meta, &ver_meta)?;
    assert_eq!(resolved.target.path, "/join.ts");
    Ok(())
}
```

## Scope

`vaeljs-remote` uses `#![forbid(unsafe_code)]`, has zero JavaScript engine dependencies (`deno_core`, `deno_error`, `v8`, and `rquickjs` are absent), and separates transport from engine loading (`vaeljs-core` wraps it in thin V8 `ModuleLoader` adapters):

* **`remote`**: `RemoteOptions`, `RemoteClient`, `RemoteTransport`, `Cache` (atomic writes, per-key lock files capped at 250 ms, monotonic `.rev` revision ordering, `.tomb` `no-store` tombstones, `.redir` bounded redirect pointers, Unix `O_NOFOLLOW` / Windows `FILE_ATTRIBUTE_REPARSE_POINT` symlink guards, and lock-free `Cache::load_offline`), `validate_url`, `display_url`, and `diagnostic_url`.
* **`github`**: `github_url` normalization for `gh:` and `github:` specifiers through `vaeljs-manifest`.
* **`jsr`**: `Specifier`, `PackageMetadata`, `VersionMetadata`, `resolve_module`, canonical `https://jsr.io` URL helpers, `Registry` trait, `RemoteRegistry`, and offline `CacheRegistry`.

### Cache layout and transport hardening

* Entries live in `$XDG_CACHE_HOME/vaeljs/packages` (when absolute) or `$HOME/.cache/vaeljs/packages` (`%USERPROFILE%\.cache\vaeljs\packages` on Windows), keyed by the SHA-256 of the canonical credential-free URL without its fragment (preserving query strings). A request that sets `RemoteRequest.accept` uses a separate key, so a different `Accept` cannot reuse that body. `None` keeps the URL-only key.
* `Cache::load_offline` takes no write locks, ignores `max-age` expiry, verifies exact length and SHA-256 checksums, fails closed on corrupt `.tomb` tombstones or corrupt/oversized entries, and follows `.redir` pointers up to `DEFAULT_MAX_REDIRECTS` (5) hops while rejecting redirect loops.
* `Cache-Control: no-store` on a `200`, `304`, or `3xx` hop suppresses caching and tombstones stale records so offline reads do not resurrect `no-store` content.
* Live HTTPS transport (`UreqTransport` + `SsrfGuardResolver`) blocks private, loopback, link-local, multicast, and metadata IP literals and DNS answers by default (`allow_private_ips = false`), bounds blocking DNS resolution (capped at `min(timeout, 10s)`), disables redirects and environment proxies, and keeps no idle connection pool.

## Features

| Feature | Default | What It Enables |
| --- | --- | --- |
| `network` | Yes | Blocking HTTPS transport (`ureq` over `rustls` + `webpki-roots`), `RemoteClient::new`, and live `jsr::RemoteRegistry` |
| `test-support` | No | Scripted `TestRemoteResponse` / `test_transport` hooks for deterministic caller tests |

## Limitations

* **Local cache verification is not a cryptographic authentication boundary:** Checksums detect corruption, torn writes, and lost-update races; an attacker who can rewrite both cached metadata and body files in the user's cache directory can keep checksums consistent.
* **HTTPS-only:** `http:`, `file:`, `data:`, and `blob:` URLs and URLs carrying embedded userinfo are rejected.
* **No dist-tags on `jsr:`:** `jsr:` requires SemVer versions or requirements (`latest` is rejected).
* **`RemoteRequest` is `#[non_exhaustive]`:** `accept` is an optional `Accept` header. `None` sends no header and keeps the historical URL-only cache key. `Some` is sent on the first GET and on conditional revalidation of that same representation, and is never served for a different `Accept`, including none. `fetch`, `fetch_with_authorization`, and `fetch_with_scoped_authorization` still pass `None`. Use `fetch_with_accept` for `application/vnd.npm.install-v1+json`, and do not set `accept` on tarball URLs. Downstream crates should not construct the struct with a literal.

## Verification

```sh
cargo test -p vaeljs-remote --all-targets
cargo test -p vaeljs-remote --no-default-features --all-targets
cargo clippy -p vaeljs-remote --all-targets -- -D warnings
cargo doc -p vaeljs-remote --no-deps
```

## Licence 📜
MIT. See [LICENSE.md](LICENSE.md).
