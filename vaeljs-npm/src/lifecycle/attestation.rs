use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

use super::{Allow, ELIGIBLE, InstallFailure, decode_hex, failure};
use crate::cas::sha256_hex;
use crate::lockfile::{LockedPackage, Lockfile};
use crate::package_json::{MAX_PACKAGE_JSON_BYTES, PackageJson};
use crate::resolver::{ResolvedNpmGraph, ResolvedNpmPackage};
use crate::tarball::{PackageTree, verify_cached_archive};

pub(super) const MAX_BYTES: usize = 1024 * 1024;
const INSTANCE_BYTES: usize = 32 * 1024 * 1024;
const PLAN_BYTES: usize = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;

// Decode the named fields with serde's duplicate/unknown-field checks, but
// only after the wire format has dispatched to visit_map (never visit_seq).
macro_rules! map_only {
    ($name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),+ $(,)? }) => {
        struct $name { $($field: $ty),+ }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Fields { $($(#[$attr])* $field: $ty),+ }

                struct Object;
                impl<'de> Visitor<'de> for Object {
                    type Value = $name;

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("a lifecycle attestation object")
                    }

                    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                        let fields = Fields::deserialize(de::value::MapAccessDeserializer::new(map))?;
                        Ok($name { $($field: fields.$field),+ })
                    }
                }
                input.deserialize_map(Object)
            }
        }
    };
}

map_only!(Envelope {
    version: u32,
    lock_sha256: String,
    #[serde(deserialize_with = "decode_entries")]
    entries: Vec<Entry>,
});

map_only!(Entry {
    instance: String,
    hook: String,
    expires_at: String,
    signature: String,
});

fn decode_entries<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<Entry>, D::Error> {
    struct Entries;

    impl<'de> Visitor<'de> for Entries {
        type Value = Vec<Entry>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "an array of at most {MAX_ENTRIES} lifecycle attestations"
            )
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::new();
            while entries.len() < MAX_ENTRIES {
                let Some(entry) = seq.next_element()? else {
                    return Ok(entries);
                };
                entries.push(entry);
            }
            // Do not deserialize or allocate another Entry at the limit.
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::custom("too many lifecycle attestations"));
            }
            Ok(entries)
        }
    }

    input.deserialize_seq(Entries)
}

struct Authorization {
    expiry: String,
    expires: OffsetDateTime,
    signature: Signature,
}

struct Attestations {
    lock_digest: String,
    by_hook: BTreeMap<(String, String), Authorization>,
}

impl Attestations {
    fn parse(bytes: &[u8], lock: &[u8], now: OffsetDateTime) -> Result<Self, InstallFailure> {
        let malformed = || failure("invalid vael.scripts.lock envelope or entry");
        if bytes.len() > MAX_BYTES {
            return Err(malformed());
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| malformed())?;
        if envelope.version != 1 {
            return Err(malformed());
        }
        if decode_hex::<32>(&envelope.lock_sha256).is_none()
            || envelope.lock_sha256 != sha256_hex(lock)
        {
            return Err(failure(
                "vael.scripts.lock does not match the original vael.lock digest",
            ));
        }
        let mut by_hook = BTreeMap::new();
        for entry in envelope.entries {
            if !safe_field(&entry.instance) || !ELIGIBLE.contains(&entry.hook.as_str()) {
                return Err(malformed());
            }
            let expires = parse_expiry(&entry.expires_at).ok_or_else(malformed)?;
            if expires <= now {
                return Err(failure("expired lifecycle attestation"));
            }
            let decoded: [u8; 64] = STANDARD
                .decode(&entry.signature)
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .filter(|bytes| STANDARD.encode(bytes) == entry.signature)
                .ok_or_else(malformed)?;
            let authorization = Authorization {
                expiry: entry.expires_at,
                expires,
                signature: Signature::from_bytes(&decoded),
            };
            if by_hook
                .insert((entry.instance, entry.hook), authorization)
                .is_some()
            {
                return Err(failure(
                    "duplicate lifecycle attestation for one instance and hook",
                ));
            }
        }
        Ok(Self {
            lock_digest: envelope.lock_sha256,
            by_hook,
        })
    }

    fn verify_hook(
        &self,
        pkg: &ResolvedNpmPackage,
        hook: &str,
        command: &str,
        key: &VerifyingKey,
        now: OffsetDateTime,
    ) -> Result<OffsetDateTime, InstallFailure> {
        let authorization = self
            .by_hook
            .get(&(pkg.instance_id.clone(), hook.to_owned()))
            .ok_or_else(|| failure("missing attestation for a selected lifecycle hook"))?;
        if authorization.expires <= now {
            return Err(failure("expired lifecycle attestation"));
        }
        let fields = Payload {
            lock: &self.lock_digest,
            instance: &pkg.instance_id,
            package: pkg.name.as_str(),
            version: &pkg.version,
            registry: &pkg.registry_origin,
            integrity: &pkg.integrity,
            tree: &pkg.tree_sha256,
            hook,
            script: &sha256_hex(command.as_bytes()),
            key: &sha256_hex(key.as_bytes()),
            expires: &authorization.expiry,
        };
        let payload = fields
            .encode()
            .ok_or_else(|| failure("invalid lifecycle attestation field"))?;
        key.verify_strict(payload.as_bytes(), &authorization.signature)
            .map_err(|_| failure("invalid Ed25519 lifecycle attestation signature"))?;
        Ok(authorization.expires)
    }
}

struct Payload<'a> {
    lock: &'a str,
    instance: &'a str,
    package: &'a str,
    version: &'a str,
    registry: &'a str,
    integrity: &'a str,
    tree: &'a str,
    hook: &'a str,
    script: &'a str,
    key: &'a str,
    expires: &'a str,
}

impl Payload<'_> {
    fn encode(&self) -> Option<String> {
        use std::fmt::Write as _;
        let mut output = String::from("vaeljs-script-attestation-v1\n");
        for (name, field) in [
            ("lock-sha256", self.lock),
            ("instance", self.instance),
            ("package", self.package),
            ("version", self.version),
            ("registry", self.registry),
            ("tarball-sri", self.integrity),
            ("tree-sha256", self.tree),
            ("hook", self.hook),
            ("executor", "sh"),
            ("script-sha256", self.script),
            ("key-id", self.key),
            ("expires-at", self.expires),
        ] {
            if !safe_field(field) {
                return None;
            }
            writeln!(&mut output, "{name}={field}").ok()?;
        }
        Some(output)
    }
}

fn safe_field(field: &str) -> bool {
    !field.is_empty() && !field.contains(['\r', '\n', '\0'])
}

fn parse_expiry(text: &str) -> Option<OffsetDateTime> {
    let bytes = text.as_bytes();
    if bytes.len() != 20
        || ![
            (4, b'-'),
            (7, b'-'),
            (10, b'T'),
            (13, b':'),
            (16, b':'),
            (19, b'Z'),
        ]
        .iter()
        .all(|&(index, byte)| bytes[index] == byte)
    {
        return None;
    }
    let digits = |start, end| {
        let field: &[u8] = &bytes[start..end];
        field.iter().try_fold(0u16, |value, digit| {
            digit
                .is_ascii_digit()
                .then(|| value * 10 + u16::from(digit - b'0'))
        })
    };
    let year = digits(0, 4)?;
    if year == 0 {
        return None;
    }
    let month = Month::try_from(digits(5, 7)? as u8).ok()?;
    let date = Date::from_calendar_date(i32::from(year), month, digits(8, 10)? as u8).ok()?;
    let time = Time::from_hms(
        digits(11, 13)? as u8,
        digits(14, 16)? as u8,
        digits(17, 19)? as u8,
    )
    .ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_utc())
}

/// Owned byte snapshots. No filesystem path is used to recover hook inputs.
/// Kept private until the release gate permits a backend to consume them.
pub(crate) struct VerifiedPlan {
    _instances: Vec<VerifiedInstance>,
}

struct VerifiedInstance {
    _id: String,
    _files: BTreeMap<String, Vec<u8>>,
    _hooks: Vec<VerifiedHook>,
}

struct VerifiedHook {
    _hook: &'static str,
    _command: String,
    _expiry: OffsetDateTime,
}

pub(super) fn verify(
    graph: &ResolvedNpmGraph,
    lock: &Lockfile,
    lock_bytes: &[u8],
    sidecar: &[u8],
    allow: &Allow,
) -> Result<VerifiedPlan, InstallFailure> {
    let now = OffsetDateTime::now_utc();
    let attestations = Attestations::parse(sidecar, lock_bytes, now)?;
    let mut remaining = allow.selectors.clone();
    let mut instances = Vec::new();
    let mut total_bytes = 0;
    for (id, pkg) in graph.instances() {
        let bare = (pkg.name.clone(), None);
        let exact = (pkg.name.clone(), Some(pkg.version.clone()));
        let matches_bare = allow.selectors.contains(&bare);
        let matches_exact = allow.selectors.contains(&exact);
        if !allow.selectors.is_empty() && !matches_bare && !matches_exact {
            continue;
        }
        remaining.remove(&bare);
        remaining.remove(&exact);

        let pin = bound_pin(lock, id, pkg)?;
        let tree = PackageTree::load_verified(
            graph.cas().cache_root(),
            &pkg.registry_origin,
            &pin.integrity,
            pin.tree_sha256.as_deref(),
        )
        .ok()
        .flatten()
        .ok_or_else(|| failure("missing or invalid pinned lifecycle package tree"))?;
        let manifest_file = tree
            .get_file("package.json")
            .ok_or_else(|| failure("lifecycle package tree has no package.json"))?;
        let manifest_bytes = graph
            .cas()
            .read_verified_bounded(
                &manifest_file.sha256,
                manifest_file.size,
                MAX_PACKAGE_JSON_BYTES,
            )
            .map_err(|_| failure("could not verify lifecycle package.json blob"))?;
        let manifest = PackageJson::parse_bytes(&manifest_bytes)
            .map_err(|_| failure("invalid verified lifecycle package.json"))?;
        if manifest.name.as_deref() != Some(pkg.name.as_str())
            || manifest.version.as_deref() != Some(&pkg.version)
        {
            return Err(failure(
                "verified lifecycle package name or version does not match its pin",
            ));
        }
        let commands: Vec<_> = ELIGIBLE
            .iter()
            .filter_map(|&hook| manifest.scripts.get(hook).map(|command| (hook, command)))
            .collect();
        if commands.is_empty() && allow.selectors.is_empty() {
            continue;
        }
        if manifest.gypfile
            || tree.has_binding_gyp
            || tree.files.contains_key("binding.gyp")
            || !tree.skipped_native.is_empty()
        {
            return Err(failure(
                "selected lifecycle package requires unsupported native build handling",
            ));
        }
        if commands.is_empty() {
            continue;
        }
        if instances.len() == 32 {
            return Err(failure("lifecycle plan exceeds 32 scripted instances"));
        }
        verify_cached_archive(graph.cas(), &pkg.registry_origin, &pin.integrity)
            .map_err(|_| failure("missing or invalid pinned lifecycle tarball archive"))?;
        let mut hooks = Vec::with_capacity(commands.len());
        for (hook, command) in commands {
            if command.len() > 16 * 1024 || command.trim().is_empty() || command.contains('\0') {
                return Err(failure("invalid or oversized lifecycle command"));
            }
            let expiry = attestations.verify_hook(pkg, hook, command, &allow.key, now)?;
            hooks.push(VerifiedHook {
                _hook: hook,
                _command: command.clone(),
                _expiry: expiry,
            });
        }
        let files = stage_files(graph, &tree, manifest_bytes, &mut total_bytes)?;
        instances.push(VerifiedInstance {
            _id: id.clone(),
            _files: files,
            _hooks: hooks,
        });
    }
    if !remaining.is_empty() {
        return Err(failure(
            "a lifecycle selector did not match a reachable npm package",
        ));
    }
    Ok(VerifiedPlan {
        _instances: instances,
    })
}

fn bound_pin<'a>(
    lock: &'a Lockfile,
    id: &str,
    pkg: &ResolvedNpmPackage,
) -> Result<&'a LockedPackage, InstallFailure> {
    let invalid = || failure("missing, changed, or ambiguous lifecycle lock binding");
    let origin = url::Url::parse(&pkg.registry_origin).map_err(|_| invalid())?;
    if origin.scheme() != "https"
        || origin.origin().ascii_serialization() != pkg.registry_origin
        || id != pkg.instance_id
        || id != format!("{}@{}~{}", pkg.name, pkg.version, pkg.ctx)
    {
        return Err(invalid());
    }
    let bare = format!("{}@{}", pkg.name, pkg.version);
    let pin = if pkg.ctx == "0" {
        if lock.packages.contains_key(id) {
            return Err(invalid());
        }
        lock.packages.get(&bare)
    } else {
        lock.packages.get(id)
    }
    .ok_or_else(invalid)?;
    if pin.version != pkg.version
        || pin.integrity != pkg.integrity
        || pin.tarball_url != pkg.tarball_url
        || pin.tree_sha256.as_deref() != Some(&pkg.tree_sha256)
        || decode_hex::<32>(&pkg.tree_sha256).is_none()
    {
        return Err(invalid());
    }
    Ok(pin)
}

fn stage_files(
    graph: &ResolvedNpmGraph,
    tree: &PackageTree,
    manifest: Vec<u8>,
    total: &mut usize,
) -> Result<BTreeMap<String, Vec<u8>>, InstallFailure> {
    if tree.files.len() > 256 {
        return Err(failure("lifecycle package exceeds 256 staged files"));
    }
    let mut files = BTreeMap::new();
    let mut directories = BTreeSet::new();
    let mut manifest = Some(manifest);
    let mut per_instance = 0;
    for (path, entry) in &tree.files {
        if path.contains('\\')
            || path.chars().any(char::is_control)
            || path.split('/').any(|part| {
                matches!(part, "" | "." | ".." | "node_modules")
                    || crate::specifier::has_windows_drive_prefix(part)
            })
            || directories.contains(path.as_str())
        {
            return Err(failure("invalid or colliding lifecycle staging path"));
        }
        for (index, _) in path.match_indices('/') {
            let dir = &path[..index];
            if files.contains_key(dir) {
                return Err(failure("colliding lifecycle staging path"));
            }
            directories.insert(dir);
        }
        let remaining = (INSTANCE_BYTES - per_instance).min(PLAN_BYTES - *total);
        if entry.size > remaining as u64 {
            return Err(failure("lifecycle staging byte budget exceeded"));
        }
        let bytes = if path == "package.json" {
            manifest
                .take()
                .ok_or_else(|| failure("duplicate lifecycle package.json"))?
        } else {
            graph
                .cas()
                .read_verified_bounded(&entry.sha256, entry.size, remaining)
                .map_err(|_| failure("could not verify lifecycle package blob"))?
        };
        per_instance += bytes.len();
        *total += bytes.len();
        files.insert(path.clone(), bytes);
    }
    Ok(files)
}

#[cfg(test)]
#[path = "attestation_tests.rs"]
mod tests;
