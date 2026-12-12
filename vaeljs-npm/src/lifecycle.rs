//! Explicit npm-only lifecycle policy. The runtime and graph resolver never
//! acquire execution authority.

mod attestation;
mod linux;

use std::collections::BTreeSet;
use std::path::Path;

use ed25519_dalek::VerifyingKey;

use crate::install::InstallFailure;
use crate::lockfile::{LOCKFILE_VERSION_V2, Lockfile};
use crate::package_json::LIFECYCLE_SCRIPT_HOOKS;
use crate::resolver::ResolvedNpmGraph;
use crate::semver::NpmVersion;
use crate::specifier::PackageName;

const ELIGIBLE: [&str; 3] = ["preinstall", "install", "postinstall"];
pub(crate) const SIDECAR: &str = "vael.scripts.lock";

type Selectors = BTreeSet<(PackageName, Option<String>)>;

/// Lifecycle behavior for a single `add` or `install` transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LifecyclePolicy(Policy);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Policy {
    #[default]
    Ignore,
    Deny,
    Allow(Box<Allow>),
}

#[derive(Clone, PartialEq, Eq)]
struct Allow {
    selectors: Selectors,
    key: VerifyingKey,
}

impl std::fmt::Debug for Allow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Allow")
            .field("selector_count", &self.selectors.len())
            .finish_non_exhaustive()
    }
}

/// Collects lifecycle switches without consuming neighboring argv elements.
/// Call only before `--` and after the npm-enabled `add`/`install` command.
#[derive(Default)]
pub struct LifecycleArgs {
    selection: Option<Selectors>,
    deny: bool,
    key: Option<VerifyingKey>,
}

impl LifecycleArgs {
    /// Consume a lifecycle switch, returning false for unrelated arguments.
    /// Errors never include supplied selector text or keys.
    pub fn push(&mut self, arg: &str) -> Result<bool, String> {
        let (flag, value) = arg
            .split_once('=')
            .map_or((arg, None), |(f, v)| (f, Some(v)));
        match flag {
            "--allow-scripts" | "--deny-lifecycle-scripts" => {
                if self.selection.is_some() || self.deny {
                    return Err("lifecycle policy switches cannot be repeated or combined".into());
                }
                if flag == "--deny-lifecycle-scripts" {
                    if value.is_some() {
                        return Err("`--deny-lifecycle-scripts` does not take a value".into());
                    }
                    self.deny = true;
                } else {
                    self.selection =
                        Some(value.map(parse_selectors).transpose()?.unwrap_or_default());
                }
            }
            "--script-key" => {
                if self.key.is_some() {
                    return Err("`--script-key` cannot be specified more than once".into());
                }
                let key = value
                    .and_then(decode_hex::<32>)
                    .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
                    .filter(|key| !key.is_weak())
                    .ok_or(
                        "`--script-key` requires `=<64 lowercase hex>` for an Ed25519 public key",
                    )?;
                self.key = Some(key);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Validate the combination and construct a transaction policy.
    pub fn finish(self) -> Result<LifecyclePolicy, String> {
        Ok(LifecyclePolicy(match (self.selection, self.key) {
            (Some(selectors), Some(key)) => Policy::Allow(Box::new(Allow { selectors, key })),
            (Some(_), None) => return Err("`--allow-scripts` requires `--script-key`".into()),
            (None, Some(_)) => return Err("`--script-key` requires `--allow-scripts`".into()),
            (None, None) if self.deny => Policy::Deny,
            (None, None) => Policy::Ignore,
        }))
    }
}

fn parse_selectors(value: &str) -> Result<Selectors, String> {
    let invalid = || {
        "invalid `--allow-scripts` selector; expected npm name with optional exact version"
            .to_owned()
    };
    if value.len() > 4096 {
        return Err("`--allow-scripts` selectors exceed 4096 bytes".into());
    }
    let mut selectors = BTreeSet::new();
    for group in value.split(',') {
        let mut words = group.split_ascii_whitespace().peekable();
        if words.peek().is_none() {
            return Err(invalid());
        }
        for word in words {
            let start = usize::from(word.starts_with('@'));
            let split = word[start..].find('@').map(|offset| start + offset);
            let (name, version) = if let Some(index) = split {
                let version = &word[index + 1..];
                let parsed = NpmVersion::parse(version).map_err(|_| invalid())?;
                if parsed.to_string() != version {
                    return Err(invalid());
                }
                (&word[..index], Some(version.to_owned()))
            } else {
                (word, None)
            };
            let name = PackageName::parse(name).map_err(|_| invalid())?;
            if !selectors.insert((name, version)) {
                return Err("duplicate `--allow-scripts` selector".into());
            }
            if selectors.len() > 128 {
                return Err("`--allow-scripts` accepts at most 128 selectors".into());
            }
        }
    }
    Ok(selectors)
}

fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    if text.len() != N * 2 {
        return None;
    }
    let mut output = [0; N];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, digits) in output.iter_mut().zip(pairs) {
        *byte = digit(digits[0])? * 16 + digit(digits[1])?;
    }
    Some(output)
}

impl LifecyclePolicy {
    pub(crate) fn audits_scripts(&self) -> bool {
        self.0 != Policy::Ignore
    }

    pub(crate) fn reject_non_npm(&self, has_other_sources: bool) -> Result<(), InstallFailure> {
        if has_other_sources && self.0 != Policy::Ignore {
            return Err(InstallFailure::Usage(
                "lifecycle policy requires an npm-only dependency graph".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn requires_attestation(&self) -> bool {
        matches!(self.0, Policy::Allow(_))
    }

    /// Snapshot the detached sidecar only for allow; ignore/deny do no trust-file I/O.
    pub(crate) fn sidecar(
        &self,
        path: &Path,
        lock: &Lockfile,
        lock_bytes: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>, InstallFailure> {
        if !self.requires_attestation() {
            return Ok(None);
        }
        if lock.version != LOCKFILE_VERSION_V2 || lock_bytes.is_none() {
            return Err(failure(
                "signed lifecycle policy requires existing vael.lock v2 pins; install without allow first",
            ));
        }
        crate::cas::read_bounded_regular_file(path, None, attestation::MAX_BYTES)
            .map(Some)
            .map_err(|_| {
                failure("cannot read bounded vael.scripts.lock for signed lifecycle policy")
            })
    }

    pub(crate) fn audit(&self, graph: &ResolvedNpmGraph) -> Result<(), InstallFailure> {
        if self.0 == Policy::Deny {
            for pkg in graph.instances().values() {
                if let Some(hook) = LIFECYCLE_SCRIPT_HOOKS
                    .iter()
                    .find(|hook| pkg.package_json.scripts.contains_key(**hook))
                {
                    return Err(failure(format!(
                        "denied lifecycle script {hook} in {}@{}",
                        pkg.name, pkg.version
                    )));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn plan(
        &self,
        graph: &ResolvedNpmGraph,
        lock: &Lockfile,
        lock_bytes: &[u8],
        sidecar: &[u8],
    ) -> Result<attestation::VerifiedPlan, InstallFailure> {
        let Policy::Allow(allow) = &self.0 else {
            return Err(failure("missing signed lifecycle policy"));
        };
        attestation::verify(graph, lock, lock_bytes, sidecar, allow)
    }
}

pub(crate) use linux::unsupported;

pub(crate) fn recheck_sidecar(path: &Path, expected: &[u8]) -> Result<(), InstallFailure> {
    match crate::cas::read_bounded_regular_file(
        path,
        Some(expected.len() as u64),
        attestation::MAX_BYTES,
    ) {
        Ok(bytes) if bytes == expected => Ok(()),
        _ => Err(failure(
            "vael.scripts.lock changed during lifecycle authorization",
        )),
    }
}

fn failure(message: impl Into<String>) -> InstallFailure {
    InstallFailure::Runtime(message.into())
}
