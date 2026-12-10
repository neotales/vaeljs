//! `gh:` and `github:` module specifiers, normalized to a GitHub raw URL.
//!
//! A specifier names a repository, a tag or commit reference, and a
//! repository-relative file:
//!
//! ```text
//! gh:owner/repo@ref/path/to/file.ts
//! github:owner/repo@ref/path/to/file.ts
//! ```
//!
//! Both schemes produce the same identity:
//! `https://raw.githubusercontent.com/owner/repo/ref/path/to/file.ts`. The
//! returned URL is then loaded as an ordinary remote module, so it uses the
//! configured [`crate::RemoteOptions`] limits, redirect policy, and cache, and
//! a relative import inside it resolves against the raw URL.
//!
//! # Accepted references
//!
//! The reference is the single segment between `@` and the next `/`. GitHub
//! resolves it as a tag, a branch, or a commit, and this parser does not
//! distinguish them: it accepts the same conservative character set for all
//! three. A full 40-character commit SHA and a tag such as `v1.2.3` are both
//! valid. A branch name containing `/` cannot be written in this grammar
//! because the first `/` ends the reference; use a tag or a full commit SHA.
//!
//! The legacy `gh:owner/repo/path/@ref` spelling continues to work. `@`
//! immediately after the repository selects the new form, and `/` selects the
//! legacy form, so the two are never guessed from ambiguous input.
//!
//! # Rejected input
//!
//! Owner, repository, reference, and path are validated before a URL is built.
//! Path traversal (`..`), empty segments, `.` and `..` segments, backslashes,
//! percent signs (so `%2e%2e` and `%2f` cannot hide traversal), queries,
//! fragments, whitespace, and control characters are rejected. The URL is
//! assembled through the `url` crate's path-segment API rather than string
//! concatenation, so no component can change the URL's structure.
//!
//! The scheme is matched case-insensitively, as URL schemes are. The grammar
//! itself lives in [`vaeljs_manifest::normalize_specifier`], so a runtime specifier
//! and a `vael.jsonc` import mapping cannot disagree about what is accepted.
//!
//! # Policy
//!
//! This module only maps a specifier to a URL. It performs no I/O and cannot
//! fetch anything. The loader accepts the result only when the runtime was
//! created with remote loading enabled. It is not an allowlist, a sandbox, or
//! SSRF protection: after the module runs it has the process's authority.

use sha2::{Digest, Sha256};
use url::Url;
use vaeljs_manifest::Error as ManifestError;
use vaeljs_manifest::NormalizedSpecifier;
use vaeljs_manifest::normalize_specifier;

use crate::remote::{RawHttpResponse, RemoteClient, RemoteError};

/// Returns the raw HTTPS URL for a `gh:` or `github:` specifier.
///
/// `None` means the specifier uses a different scheme and is not this parser's
/// concern. `Some(Err(reason))` is a syntax or validation failure; the reason is
/// safe to show and never echoes the input.
///
/// Validation happens before any network access or cache lookup. A successful
/// URL is credential-free and has no query or fragment.
pub fn github_url(specifier: &str) -> Option<Result<Url, String>> {
    let (scheme, rest) = specifier.split_once(':')?;
    let canonical_scheme = if scheme.eq_ignore_ascii_case("gh") {
        "gh"
    } else if scheme.eq_ignore_ascii_case("github") {
        "github"
    } else {
        return None;
    };
    Some(parse(canonical_scheme, rest))
}

/// Parses the text after the scheme through the shared manifest grammar.
fn parse(scheme: &str, rest: &str) -> Result<Url, String> {
    // Rebuild the specifier with a lower-case scheme: URL schemes are
    // case-insensitive, while the shared parser documents case-sensitive
    // scheme matching for the manifest format it also serves.
    let canonical = format!("{scheme}:{rest}");
    match normalize_specifier(&canonical) {
        Ok(NormalizedSpecifier::Gh(gh)) => Url::parse(gh.url()).map_err(|_| {
            "the GitHub raw URL could not be built from the validated coordinate".to_string()
        }),
        // Package form is a different identity. File-form `github_url` must not
        // turn it into a raw URL. The message matches the historical file-form
        // rejection so existing entry checks stay stable.
        Ok(NormalizedSpecifier::GithubPackage(_)) => Err(
            "the GitHub specifier is invalid: a gh: or github: specifier must include a file path after `owner/repo@reference/`"
                .to_string(),
        ),
        Ok(_) => Err("the GitHub specifier did not normalize to a GitHub coordinate".to_string()),
        Err(ManifestError::InvalidSpecifier { reason }) => {
            Err(format!("the GitHub specifier is invalid: {reason}"))
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Headers sent on every GitHub API request. No `Authorization` header is set.
const GITHUB_API_HEADERS: &[(&str, &str)] = &[
    ("User-Agent", "vaeljs"),
    ("Accept", "application/vnd.github+json"),
    ("X-GitHub-Api-Version", "2026-03-10"),
];

const GITHUB_API_HOST: &str = "api.github.com";
const CODELOAD_HOST: &str = "codeload.github.com";
const PRIVATE_REPO: &str =
    "repository is not publicly readable; private GitHub packages are not supported";
const API_BODY_LIMIT: usize = 1024 * 1024;

/// A pinned GitHub commit plus the compressed archive that was downloaded for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubArchive {
    /// 40-character lowercase commit SHA.
    pub commit: String,
    /// Ref the caller asked for. `None` when the default branch was used.
    pub requested_ref: Option<String>,
    /// Raw compressed archive bytes.
    pub compressed: Vec<u8>,
    /// Lowercase SHA-256 hex of `compressed`.
    pub archive_sha256: String,
}

/// Failure from GitHub ref resolution or archive download.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GithubError {
    /// The repository is private or missing.
    #[error("{PRIVATE_REPO}")]
    Private,
    /// The ref, redirect, or archive was rejected.
    #[error("{0}")]
    Rejected(String),
}

/// Accepts an archive redirect only when it is `https` on the default port, has
/// no userinfo, its host is exactly `codeload.github.com`, and its path contains
/// `sha`.
///
/// Any other host, including `raw.githubusercontent.com`, a non-default port, or
/// a path that does not contain the commit SHA, fails closed. The location text
/// is not echoed. `sha` must be 40 lowercase hex characters.
pub fn validate_github_archive_redirect(
    location: &str,
    base: &Url,
    sha: &str,
) -> Result<Url, String> {
    let target = match Url::parse(location) {
        Ok(url) => url,
        Err(_) => base
            .join(location)
            .map_err(|_| "refusing a GitHub archive redirect".to_owned())?,
    };
    if target.scheme() != "https" {
        return Err("refusing a GitHub archive redirect that is not https".to_owned());
    }
    if !target.username().is_empty() || target.password().is_some() {
        return Err("refusing a GitHub archive redirect with userinfo".to_owned());
    }
    if target.host_str() != Some(CODELOAD_HOST) {
        return Err(
            "refusing a GitHub archive redirect to a host other than codeload.github.com"
                .to_owned(),
        );
    }
    // `port()` is `None` for the scheme default, including an explicit `:443`.
    // Any other port is rejected before a byte is fetched.
    if target.port().is_some() {
        return Err(
            "refusing a GitHub archive redirect that does not use the default https port"
                .to_owned(),
        );
    }
    if !is_full_sha(sha) || !target.path().contains(sha) {
        return Err(
            "refusing a GitHub archive redirect whose path does not contain the commit SHA"
                .to_owned(),
        );
    }
    Ok(target)
}

/// Resolves `requested_ref` to a 40-character commit and downloads the archive.
///
/// `requested_ref` is `None` for the default branch. Abbreviated SHAs are
/// rejected. Annotated tags are peeled once. The archive redirect host must be
/// `codeload.github.com`.
pub fn fetch_github_package(
    client: &RemoteClient,
    owner: &str,
    repo: &str,
    requested_ref: Option<&str>,
    max_compressed_bytes: usize,
) -> Result<GithubArchive, GithubError> {
    let commit = resolve_commit(client, owner, repo, requested_ref)?;
    let (compressed, archive_sha256) =
        download_archive(client, owner, repo, &commit, max_compressed_bytes)?;
    Ok(GithubArchive {
        commit,
        requested_ref: requested_ref.map(str::to_owned),
        compressed,
        archive_sha256,
    })
}

/// Resolves a ref to a 40-character lowercase commit SHA.
pub fn resolve_github_commit(
    client: &RemoteClient,
    owner: &str,
    repo: &str,
    requested_ref: Option<&str>,
) -> Result<String, GithubError> {
    resolve_commit(client, owner, repo, requested_ref)
}

fn resolve_commit(
    client: &RemoteClient,
    owner: &str,
    repo: &str,
    requested_ref: Option<&str>,
) -> Result<String, GithubError> {
    let reference = match requested_ref {
        None => {
            let repo_doc = github_get(client, &repo_url(owner, repo)?)?;
            json_string(&repo_doc, "default_branch")?
        }
        Some(reference) => {
            // Reject every all-hex ref that is not exactly 40 lowercase hex
            // characters before any network call. Mixed case, uppercase, and
            // abbreviated SHAs are not branch names.
            if is_rejected_hex_ref(reference) {
                return Err(GithubError::Rejected(
                    "abbreviated GitHub SHA is not accepted; use a full 40-character lowercase commit"
                        .to_owned(),
                ));
            }
            if is_full_sha(reference) {
                let doc = github_get(client, &commits_url(owner, repo, reference)?)?;
                let sha = json_string(&doc, "sha")?;
                if sha != reference {
                    return Err(GithubError::Rejected(
                        "GitHub commit SHA did not match the requested SHA".to_owned(),
                    ));
                }
                return Ok(sha);
            }
            reference.to_owned()
        }
    };
    match github_get_status(client, &commits_url(owner, repo, &reference)?)? {
        GithubHttp::Ok(doc) => json_string(&doc, "sha"),
        GithubHttp::NotFound => resolve_tag(client, owner, repo, &reference),
        GithubHttp::Private => Err(GithubError::Private),
    }
}

fn resolve_tag(
    client: &RemoteClient,
    owner: &str,
    repo: &str,
    reference: &str,
) -> Result<String, GithubError> {
    let doc = github_get(client, &tag_ref_url(owner, repo, reference)?)?;
    let object = json_object(&doc, "object")?;
    let sha = json_string(object, "sha")?;
    let kind = json_string(object, "type")?;
    match kind.as_str() {
        "commit" => Ok(sha),
        "tag" => peel_annotated_tag(client, owner, repo, &sha),
        _ => Err(GithubError::Rejected(
            "GitHub tag did not point at a commit".to_owned(),
        )),
    }
}

fn peel_annotated_tag(
    client: &RemoteClient,
    owner: &str,
    repo: &str,
    tag_sha: &str,
) -> Result<String, GithubError> {
    let doc = github_get(client, &tag_object_url(owner, repo, tag_sha)?)?;
    let object = json_object(&doc, "object")?;
    let sha = json_string(object, "sha")?;
    let kind = json_string(object, "type")?;
    if kind == "commit" && is_full_sha(&sha) {
        return Ok(sha);
    }
    Err(GithubError::Rejected(
        "annotated tag peel did not yield a commit; a second peel is not performed".to_owned(),
    ))
}

fn download_archive(
    client: &RemoteClient,
    owner: &str,
    repo: &str,
    sha: &str,
    max_compressed_bytes: usize,
) -> Result<(Vec<u8>, String), GithubError> {
    let mut url = tarball_url(owner, repo, sha)?;
    for _ in 0..5 {
        let response = github_request(client, &url, max_compressed_bytes)?;
        if (300..400).contains(&response.status) {
            let location = response.location.as_deref().ok_or_else(|| {
                GithubError::Rejected("GitHub archive redirect has no Location".to_owned())
            })?;
            url = validate_github_archive_redirect(location, &url, sha)
                .map_err(GithubError::Rejected)?;
            continue;
        }
        if response.status == 401 || response.status == 404 {
            return Err(GithubError::Private);
        }
        if response.status != 200 {
            return Err(GithubError::Rejected(format!(
                "GitHub archive download failed with HTTP {}",
                response.status
            )));
        }
        if response.body.len() > max_compressed_bytes {
            return Err(GithubError::Rejected(format!(
                "GitHub archive exceeds the {max_compressed_bytes}-byte limit"
            )));
        }
        let archive_sha256 = hex_sha256(&response.body);
        return Ok((response.body, archive_sha256));
    }
    Err(GithubError::Rejected(
        "GitHub archive download followed too many redirects".to_owned(),
    ))
}

enum GithubHttp {
    Ok(serde_json::Value),
    NotFound,
    Private,
}

fn github_get(client: &RemoteClient, url: &Url) -> Result<serde_json::Value, GithubError> {
    match github_get_status(client, url)? {
        GithubHttp::Ok(value) => Ok(value),
        GithubHttp::NotFound | GithubHttp::Private => Err(GithubError::Private),
    }
}

fn github_get_status(client: &RemoteClient, url: &Url) -> Result<GithubHttp, GithubError> {
    let response = github_request(client, url, API_BODY_LIMIT)?;
    if response.status == 401 {
        return Ok(GithubHttp::Private);
    }
    if response.status == 404 {
        return Ok(GithubHttp::NotFound);
    }
    if response.status != 200 {
        return Err(GithubError::Rejected(format!(
            "GitHub API request failed with HTTP {}",
            response.status
        )));
    }
    let value = serde_json::from_slice(&response.body)
        .map_err(|_| GithubError::Rejected("GitHub API response was malformed".to_owned()))?;
    Ok(GithubHttp::Ok(value))
}

fn github_request(
    client: &RemoteClient,
    url: &Url,
    max_bytes: usize,
) -> Result<RawHttpResponse, GithubError> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.host_str(), Some(GITHUB_API_HOST | CODELOAD_HOST))
    {
        return Err(GithubError::Rejected(
            "refusing a GitHub request that is not api.github.com or codeload.github.com"
                .to_owned(),
        ));
    }
    client
        .get_once(url, GITHUB_API_HEADERS, max_bytes)
        .map_err(map_remote)
}

fn map_remote(error: RemoteError) -> GithubError {
    GithubError::Rejected(error.to_string())
}

fn repo_url(owner: &str, repo: &str) -> Result<Url, GithubError> {
    api_url(&["repos", owner, repo])
}

fn commits_url(owner: &str, repo: &str, reference: &str) -> Result<Url, GithubError> {
    api_url(&["repos", owner, repo, "commits", reference])
}

fn tag_ref_url(owner: &str, repo: &str, reference: &str) -> Result<Url, GithubError> {
    api_url(&["repos", owner, repo, "git", "ref", "tags", reference])
}

fn tag_object_url(owner: &str, repo: &str, sha: &str) -> Result<Url, GithubError> {
    api_url(&["repos", owner, repo, "git", "tags", sha])
}

fn tarball_url(owner: &str, repo: &str, sha: &str) -> Result<Url, GithubError> {
    api_url(&["repos", owner, repo, "tarball", sha])
}

fn api_url(segments: &[&str]) -> Result<Url, GithubError> {
    let mut url = Url::parse("https://api.github.com/")
        .map_err(|_| GithubError::Rejected("could not build a GitHub API URL".to_owned()))?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| GithubError::Rejected("could not build a GitHub API URL".to_owned()))?;
        path.pop_if_empty();
        for segment in segments {
            path.push(segment);
        }
    }
    Ok(url)
}

fn json_string(value: &serde_json::Value, field: &str) -> Result<String, GithubError> {
    value
        .get(field)
        .and_then(|item| item.as_str())
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| GithubError::Rejected("GitHub API response was malformed".to_owned()))
}

fn json_object<'a>(
    value: &'a serde_json::Value,
    field: &str,
) -> Result<&'a serde_json::Value, GithubError> {
    value
        .get(field)
        .filter(|item| item.is_object())
        .ok_or_else(|| GithubError::Rejected("GitHub API response was malformed".to_owned()))
}

fn is_full_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// True for an all-hex ref that is not exactly 40 lowercase hex characters.
///
/// Length 1–3 is left alone: those can be real branch names. Length >= 4 covers
/// Git's shortest abbreviation and every uppercase or mixed-case SHA, including
/// a 40-character uppercase hex string.
fn is_rejected_hex_ref(value: &str) -> bool {
    value.len() >= 4 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) && !is_full_sha(value)
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(specifier: &str) -> String {
        github_url(specifier)
            .unwrap_or_else(|| panic!("{specifier}: not a GitHub scheme"))
            .unwrap_or_else(|reason| panic!("{specifier}: {reason}"))
            .to_string()
    }

    fn rejected(specifier: &str) -> String {
        github_url(specifier)
            .unwrap_or_else(|| panic!("{specifier}: not a GitHub scheme"))
            .expect_err(specifier)
    }

    #[test]
    fn builds_the_same_raw_url_for_both_schemes() {
        assert_eq!(
            ok("gh:owner/repo@v1.2.3/src/mod.ts"),
            "https://raw.githubusercontent.com/owner/repo/v1.2.3/src/mod.ts"
        );
        assert_eq!(
            ok("github:owner/repo@v1.2.3/src/mod.ts"),
            ok("gh:owner/repo@v1.2.3/src/mod.ts")
        );
        assert_eq!(
            ok("GitHub:owner/repo@0123456789abcdef0123456789abcdef01234567/a/b.ts"),
            "https://raw.githubusercontent.com/owner/repo/0123456789abcdef0123456789abcdef01234567/a/b.ts"
        );
    }

    #[test]
    fn keeps_the_legacy_spelling_working() {
        assert_eq!(
            ok("gh:owner/repo/src/mod.ts/@v1.2.3"),
            "https://raw.githubusercontent.com/owner/repo/v1.2.3/src/mod.ts"
        );
        assert_eq!(
            ok("gh:owner/repo/dir@name/mod.ts/@0123456789abcdef"),
            "https://raw.githubusercontent.com/owner/repo/0123456789abcdef/dir@name/mod.ts"
        );
    }

    #[test]
    fn reads_the_reference_as_one_segment() {
        // Documented ambiguity: `feature` is the reference and `x/mod.ts` the
        // path. A branch named `feature/x` cannot be written.
        assert_eq!(
            ok("github:o/r@feature/x/mod.ts"),
            "https://raw.githubusercontent.com/o/r/feature/x/mod.ts"
        );
        // A path may contain `@`, including a segment that starts with it.
        assert_eq!(
            ok("github:o/r@v1/dir/@x.ts"),
            "https://raw.githubusercontent.com/o/r/v1/dir/@x.ts"
        );
    }

    #[test]
    fn rejects_unsafe_or_ambiguous_input() {
        for specifier in [
            "gh:o/r",
            "gh:o/r@v1",
            "gh:o/r@v1/",
            "gh:o/r@/mod.ts",
            "gh:o/r@@v1/mod.ts",
            "gh:o/r@v1//mod.ts",
            "gh:o/r@v1/./mod.ts",
            "gh:o/r@v1/../mod.ts",
            "gh:o/r@v1/%2e%2e/mod.ts",
            "gh:o/r@v1/a%2fb.ts",
            "gh:o/r@v1/a\\b.ts",
            "gh:o/r@v1/a?token=secret",
            "gh:o/r@v1/a#fragment",
            "gh:o/r@v1/a b.ts",
            "gh:o/r@..hidden/mod.ts",
            "gh:o/r@-branch/mod.ts",
            "gh:o/r/mod.ts/@feature/x",
            "gh:-owner/r@v1/mod.ts",
            "gh:owner/.git@v1/mod.ts",
            "github:o/r@v1/../x.ts",
        ] {
            let reason = rejected(specifier);
            assert!(!reason.is_empty(), "{specifier}");
        }
    }

    #[test]
    fn rejects_a_credential_like_authority() {
        // The owner parser has no `@`, `:`, or `/`, so these cannot become a
        // URL authority with credentials.
        for specifier in [
            "gh:user:pass@host/r@v1/mod.ts",
            "github:user@host/repo@v1/mod.ts",
        ] {
            rejected(specifier);
        }
    }

    #[test]
    fn non_github_schemes_are_not_claimed() {
        assert!(github_url("https://mods.test/x.ts").is_none());
        assert!(github_url("./local.ts").is_none());
        assert!(github_url("vael:path").is_none());
    }
}

#[cfg(test)]
mod package_resolution_tests {
    use std::sync::Arc;

    use super::*;
    use crate::remote::{RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport};

    struct Script {
        routes: Vec<(String, u16, Option<String>, String)>,
    }

    impl RemoteTransport for Script {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            let url = request.url.as_str();
            let route = self
                .routes
                .iter()
                .find(|(prefix, _, _, _)| url.starts_with(prefix))
                .ok_or_else(|| format!("unexpected {url}"))?;
            Ok(RemoteResponse {
                status: route.1,
                location: route.2.clone(),
                declared_length: None,
                etag: None,
                last_modified: None,
                cache_control: None,
                date: None,
                age: None,
                content_type: None,
                body: Box::new(std::io::Cursor::new(route.3.clone().into_bytes())),
            })
        }
    }

    fn client(routes: Vec<(String, u16, Option<String>, String)>) -> RemoteClient {
        RemoteClient::with_transport(
            RemoteOptions::new().without_cache(),
            Arc::new(Script { routes }),
        )
    }

    /// A transport that fails if resolution makes a request. Hex-ref rejection
    /// must happen before this is called.
    struct Refuse;

    impl RemoteTransport for Refuse {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            let _ = request;
            Err("network call".to_owned())
        }
    }

    fn refusing_client() -> RemoteClient {
        RemoteClient::with_transport(RemoteOptions::new().without_cache(), Arc::new(Refuse))
    }

    #[test]
    fn archive_redirect_rejects_other_hosts() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let base = Url::parse(&format!(
            "https://api.github.com/repos/acme/widgets/tarball/{sha}"
        ))
        .unwrap();
        for location in [
            "https://evil.example/archive.tar.gz",
            "https://raw.githubusercontent.com/acme/widgets/abc/mod.ts",
            "http://codeload.github.com/acme/widgets/legacy.tar.gz",
            &format!("https://user:secret@codeload.github.com/acme/widgets/{sha}.tar.gz"),
            "https://codeload.github.com.evil.example/acme/widgets/legacy.tar.gz",
        ] {
            assert!(
                validate_github_archive_redirect(location, &base, sha).is_err(),
                "{location}"
            );
        }
        let ok = validate_github_archive_redirect(
            &format!("https://codeload.github.com/acme/widgets/{sha}/legacy.tar.gz"),
            &base,
            sha,
        )
        .expect("codeload");
        assert_eq!(ok.host_str(), Some("codeload.github.com"));
        assert!(ok.port().is_none());
    }

    #[test]
    fn archive_redirect_rejects_non_default_port_and_missing_sha() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let base = Url::parse(&format!(
            "https://api.github.com/repos/acme/widgets/tarball/{sha}"
        ))
        .unwrap();
        let port = format!("https://codeload.github.com:8443/acme/widgets/{sha}.tar.gz");
        let port_err = validate_github_archive_redirect(&port, &base, sha).unwrap_err();
        assert!(port_err.contains("port"), "{port_err}");
        let missing = "https://codeload.github.com/acme/widgets/legacy.tar.gz";
        let missing_err = validate_github_archive_redirect(missing, &base, sha).unwrap_err();
        assert!(missing_err.contains("commit SHA"), "{missing_err}");
        let explicit_default = format!("https://codeload.github.com:443/acme/widgets/{sha}.tar.gz");
        let ok = validate_github_archive_redirect(&explicit_default, &base, sha)
            .expect("explicit 443 is the default https port");
        assert!(ok.port().is_none());
        assert!(ok.path().contains(sha));
    }

    #[test]
    fn abbreviated_sha_is_rejected_without_a_network_call() {
        let remote = refusing_client();
        let err = resolve_github_commit(&remote, "acme", "widgets", Some("abcdef1")).unwrap_err();
        assert!(err.to_string().contains("abbreviated"), "{err}");
        assert!(!err.to_string().contains("network"), "{err}");
    }

    #[test]
    fn mixed_and_uppercase_hex_refs_are_rejected_without_a_network_call() {
        let remote = refusing_client();
        let uppercase_40 = "A".repeat(40);
        for reference in ["ABCDEF1", "AbCdEf1", uppercase_40.as_str()] {
            let err =
                resolve_github_commit(&remote, "acme", "widgets", Some(reference)).unwrap_err();
            let message = err.to_string();
            assert!(message.contains("abbreviated"), "{reference}: {message}");
            assert!(
                !message.contains("network") && !message.contains("api.github.com"),
                "{reference} reached the network: {message}"
            );
        }
    }

    #[test]
    fn full_sha_must_match_the_api_response() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let other = "fedcba9876543210fedcba9876543210fedcba98";
        let remote = client(vec![(
            format!("https://api.github.com/repos/acme/widgets/commits/{sha}"),
            200,
            None,
            format!(r#"{{"sha":"{other}"}}"#),
        )]);
        let err = resolve_github_commit(&remote, "acme", "widgets", Some(sha)).unwrap_err();
        assert!(err.to_string().contains("did not match"), "{err}");
    }

    #[test]
    fn annotated_tag_is_peeled_once() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let tag = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let remote = client(vec![
            (
                "https://api.github.com/repos/acme/widgets/commits/v1".to_owned(),
                404,
                None,
                "{}".to_owned(),
            ),
            (
                "https://api.github.com/repos/acme/widgets/git/ref/tags/v1".to_owned(),
                200,
                None,
                format!(r#"{{"object":{{"sha":"{tag}","type":"tag"}}}}"#),
            ),
            (
                format!("https://api.github.com/repos/acme/widgets/git/tags/{tag}"),
                200,
                None,
                format!(r#"{{"object":{{"sha":"{commit}","type":"commit"}}}}"#),
            ),
        ]);
        let resolved = resolve_github_commit(&remote, "acme", "widgets", Some("v1")).unwrap();
        assert_eq!(resolved, commit);
    }

    #[test]
    fn a_second_annotated_tag_peel_is_rejected() {
        let tag = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let nested = "fedcba9876543210fedcba9876543210fedcba98";
        let remote = client(vec![
            (
                "https://api.github.com/repos/acme/widgets/commits/v1".to_owned(),
                404,
                None,
                "{}".to_owned(),
            ),
            (
                "https://api.github.com/repos/acme/widgets/git/ref/tags/v1".to_owned(),
                200,
                None,
                format!(r#"{{"object":{{"sha":"{tag}","type":"tag"}}}}"#),
            ),
            (
                format!("https://api.github.com/repos/acme/widgets/git/tags/{tag}"),
                200,
                None,
                format!(r#"{{"object":{{"sha":"{nested}","type":"tag"}}}}"#),
            ),
        ]);
        let err = resolve_github_commit(&remote, "acme", "widgets", Some("v1")).unwrap_err();
        assert!(err.to_string().contains("second peel"), "{err}");
    }
}
