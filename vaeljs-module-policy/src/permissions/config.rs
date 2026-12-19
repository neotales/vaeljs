//! Launcher permission configuration from environment variables and
//! composition with CLI, environment, and active manifest layers.

use std::path::Path;

use super::matcher::{Platform, validate_base};
use super::policy::{PermissionLayer, PermissionPolicy};
use super::rule::parse_cli_permission_flag;
use super::types::{Effect, MAX_RULE_TEXT_BYTES, PermissionDomain, PermissionError};

/// Parsed permission configuration from the `VAELJS_*` environment variables.
///
/// The configuration is read once by the trusted CLI launcher before guest
/// runtime boot. It contains the combined allow/deny layer, an optional local
/// policy script path, and whether any rule was present.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvPermissionConfig {
    /// Combined allow/deny rules parsed from the recognized environment variables.
    pub layer: PermissionLayer,
    /// Optional local policy script path from `VAELJS_POLICY`.
    pub policy_path: Option<String>,
    /// Whether at least one permission rule was parsed into [`Self::layer`].
    pub has_any_rule: bool,
}

const KEY_ALLOW_ALL: usize = 0;
const KEY_DENY_ALL: usize = 1;
const KEY_ALLOW_DOMAIN_START: usize = 2;
const KEY_DENY_DOMAIN_START: usize = 9;
const KEY_PERMISSIONS: usize = 16;
const KEY_POLICY: usize = 17;
const ENV_KEY_COUNT: usize = 18;

const ENV_KEYS: [&str; ENV_KEY_COUNT] = [
    "VAELJS_ALLOW_ALL",
    "VAELJS_DENY_ALL",
    "VAELJS_ALLOW_FS",
    "VAELJS_ALLOW_ENV",
    "VAELJS_ALLOW_NET",
    "VAELJS_ALLOW_RUN",
    "VAELJS_ALLOW_FFI",
    "VAELJS_ALLOW_NATIVE",
    "VAELJS_ALLOW_SYS",
    "VAELJS_DENY_FS",
    "VAELJS_DENY_ENV",
    "VAELJS_DENY_NET",
    "VAELJS_DENY_RUN",
    "VAELJS_DENY_FFI",
    "VAELJS_DENY_NATIVE",
    "VAELJS_DENY_SYS",
    "VAELJS_PERMISSIONS",
    "VAELJS_POLICY",
];

fn recognized_env_key(key: &str, platform: Platform) -> Option<usize> {
    ENV_KEYS.iter().position(|known| match platform {
        Platform::Unix => key == *known,
        Platform::Windows => key.eq_ignore_ascii_case(known),
    })
}

/// Parses the recognized `VAELJS_*` permission environment variables.
///
/// Recognized variables are:
/// - `VAELJS_ALLOW_ALL` and `VAELJS_DENY_ALL`, accepting `1`/`true`
///   (ASCII case-insensitive); `0`/`false`/empty are ignored and anything else
///   is invalid.
/// - `VAELJS_ALLOW_{ENV,FS,NET,RUN,FFI,SYS,NATIVE}` and
///   `VAELJS_DENY_{ENV,FS,NET,RUN,FFI,SYS,NATIVE}`, ignoring empty/`0`/`false`,
///   treating `1`/`true` as a bare domain rule, and otherwise parsing
///   `;`/newline-separated domain rule bodies with the CLI flag grammar.
/// - `VAELJS_PERMISSIONS`, a whitespace/newline-separated list of complete
///   `--allow-*`/`--deny-*` CLI permission flags.
/// - `VAELJS_POLICY`, a non-empty local policy path without control characters.
///
/// Unrecognized keys are ignored. Duplicate recognized keys fail closed with
/// [`PermissionError::InvalidCombination`]; on Windows key matching is ASCII
/// case-insensitive. Relative filesystem selectors are resolved against
/// `base_dir`. The aggregate raw recognized key/value input is capped at
/// [`MAX_RULE_TEXT_BYTES`] before parsing. Rule count, selector size, and total
/// rule text bounds are the same as a single CLI permission layer.
///
/// # Errors
///
/// Returns [`PermissionError::InvalidBase`] when `base_dir` is not absolute
/// UTF-8, [`PermissionError::LimitExceeded`] when the raw input budget or a
/// layer bound is exceeded, [`PermissionError::InvalidCombination`] for
/// malformed booleans, duplicate recognized keys, or a malformed
/// `VAELJS_POLICY` path, and any flag/rule error from the underlying grammar
/// parser.
pub fn parse_env_permissions<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    base_dir: &Path,
) -> Result<EnvPermissionConfig, PermissionError> {
    parse_env_permissions_on(entries, base_dir, Platform::host())
}

fn parse_env_permissions_on<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    base_dir: &Path,
    platform: Platform,
) -> Result<EnvPermissionConfig, PermissionError> {
    validate_base(base_dir)?;

    let mut slots: [Option<&str>; ENV_KEY_COUNT] = [None; ENV_KEY_COUNT];
    let mut raw_bytes: usize = 0;
    for (key, value) in entries {
        let Some(index) = recognized_env_key(key, platform) else {
            continue;
        };
        if slots[index].is_some() {
            return Err(PermissionError::InvalidCombination);
        }
        raw_bytes = raw_bytes
            .checked_add(key.len())
            .and_then(|total| total.checked_add(value.len()))
            .ok_or(PermissionError::LimitExceeded)?;
        if raw_bytes > MAX_RULE_TEXT_BYTES {
            return Err(PermissionError::LimitExceeded);
        }
        slots[index] = Some(value);
    }

    let mut layer = PermissionLayer::closed();

    if let Some(value) = slots[KEY_ALLOW_ALL]
        && parse_env_boolean(value)?
    {
        apply_flag(&mut layer, "--allow-all", base_dir)?;
    }
    if let Some(value) = slots[KEY_DENY_ALL]
        && parse_env_boolean(value)?
    {
        apply_flag(&mut layer, "--deny-all", base_dir)?;
    }

    for (index, domain) in PermissionDomain::ALL.into_iter().enumerate() {
        if let Some(value) = slots[KEY_ALLOW_DOMAIN_START + index] {
            apply_domain_var(&mut layer, Effect::Allow, domain, value, base_dir)?;
        }
        if let Some(value) = slots[KEY_DENY_DOMAIN_START + index] {
            apply_domain_var(&mut layer, Effect::Deny, domain, value, base_dir)?;
        }
    }

    if let Some(value) = slots[KEY_PERMISSIONS] {
        for token in value.split_whitespace() {
            apply_flag(&mut layer, token, base_dir)?;
        }
    }

    let mut policy_path = None;
    if let Some(value) = slots[KEY_POLICY] {
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(PermissionError::InvalidCombination);
        }
        policy_path = Some(value.to_owned());
    }

    let has_any_rule = !layer.is_empty();
    Ok(EnvPermissionConfig {
        layer,
        policy_path,
        has_any_rule,
    })
}

fn parse_env_boolean(value: &str) -> Result<bool, PermissionError> {
    if value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false") {
        Ok(false)
    } else if value == "1" || value.eq_ignore_ascii_case("true") {
        Ok(true)
    } else {
        Err(PermissionError::InvalidCombination)
    }
}

fn apply_flag(
    layer: &mut PermissionLayer,
    flag: &str,
    base_dir: &Path,
) -> Result<(), PermissionError> {
    let rule = parse_cli_permission_flag(flag, base_dir)?;
    layer.insert_rule(rule)
}

fn apply_domain_var(
    layer: &mut PermissionLayer,
    effect: Effect,
    domain: PermissionDomain,
    value: &str,
    base_dir: &Path,
) -> Result<(), PermissionError> {
    if value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false") {
        return Ok(());
    }
    if value == "1" || value.eq_ignore_ascii_case("true") {
        let flag = format!("--{}-{}", effect.as_str(), domain.as_str());
        return apply_flag(layer, &flag, base_dir);
    }
    for segment in value.split([';', '\n']) {
        let segment = segment.strip_suffix('\r').unwrap_or(segment);
        let segment = segment.trim_start();
        if segment.trim().is_empty() {
            continue;
        }
        // Preserve trailing whitespace after `@`: it can be meaningful in a
        // selector payload. Trim formatting whitespace only before the first
        // selector delimiter.
        let segment = if segment.contains('@') {
            segment
        } else {
            segment.trim_end()
        };
        let flag = format!("--{}-{}={}", effect.as_str(), domain.as_str(), segment);
        apply_flag(layer, &flag, base_dir)?;
    }
    Ok(())
}

/// How active project manifest permission blocks are composed with CLI and
/// environment rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ManifestPermissionMode {
    /// Manifest `allow` blocks are only an allow ceiling. Every explicit
    /// `allow` layer intersects with the CLI/env grants; `allow: []` caps at
    /// none, while an omitted `allow` imposes no ceiling and adds only denies.
    #[default]
    CeilingOnly,
    /// Manifest `allow` rules grant permissions for local project runs when
    /// the launcher supplied no positive allow rules of its own. When
    /// explicit launcher allow rules are present (CLI `--allow-*`,
    /// `VAELJS_ALLOW_*`, or `--allow-all`, unless the launcher rules are
    /// pure denies), manifest allows intersect with the explicit ceiling
    /// and can never widen it. Multiple manifest layers always intersect
    /// (a workspace member can never widen the root). An explicit empty
    /// `allow: []` still caps at none. Denies from the CLI, environment,
    /// and manifest always override.
    ActiveLocal,
}

/// One resolved manifest permission block that preserves whether `allow` was
/// omitted (`None`) or explicitly present (`Some`, including an explicit empty
/// layer from `"allow": []`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestPermissionLayer {
    /// Explicit manifest allow layer, or `None` when `allow` was omitted.
    pub allow: Option<PermissionLayer>,
    /// Manifest deny veto rules.
    pub deny: PermissionLayer,
}

impl ManifestPermissionLayer {
    /// Creates a manifest layer from its optional allow block and deny block.
    #[must_use]
    pub fn new(allow: Option<PermissionLayer>, deny: PermissionLayer) -> Self {
        Self { allow, deny }
    }

    /// Creates an identity manifest layer with omitted `allow` and no denies.
    #[must_use]
    pub fn identity() -> Self {
        Self::default()
    }
}

/// Inputs to [`compose_cli_permissions`] for one CLI launcher invocation.
#[derive(Clone, Debug, Default)]
pub struct LauncherPermissionInputs {
    /// Whether `--only-explicit` was passed.
    ///
    /// When true, [`Self::env_config`] and [`Self::manifest_layers`] are
    /// ignored completely, while an explicit CLI `--policy` is retained.
    pub only_explicit: bool,
    /// Parsed `VAELJS_*` environment configuration, including `VAELJS_POLICY`.
    pub env_config: EnvPermissionConfig,
    /// How manifest layers are interpreted. Defaults to
    /// [`ManifestPermissionMode::CeilingOnly`]; local project CLI runs opt into
    /// [`ManifestPermissionMode::ActiveLocal`] explicitly.
    pub manifest_mode: ManifestPermissionMode,
    /// Active local `vael.jsonc`/`vael.json` permission blocks, already
    /// resolved against their declaring directories and preserving omitted
    /// `allow` versus explicit `"allow": []`.
    pub manifest_layers: Vec<ManifestPermissionLayer>,
    /// Explicit CLI permission layer built from `--allow-*`/`--deny-*`.
    pub cli_layer: PermissionLayer,
    /// Explicit CLI `--policy` path.
    pub cli_policy: Option<String>,
}

/// Effective permission policy and selected policy path for a launcher run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedLauncherPermissions {
    /// Composed policy. Explicit CLI --allow* rules grant the local layer;
    /// manifest layers either cap that layer (`CeilingOnly`) or grant for
    /// local runs (`ActiveLocal`), and matching denies always win.
    pub policy: PermissionPolicy,
    /// Selected local policy path.
    ///
    /// An explicit CLI `--policy` overrides `VAELJS_POLICY`. When
    /// `--only-explicit` is set, `VAELJS_POLICY` and all environment and
    /// manifest rules are ignored, while an explicit CLI `--policy` is
    /// retained.
    pub policy_path: Option<String>,
    /// Whether environment and manifest permission sources were ignored.
    pub only_explicit: bool,
}

/// Composes CLI, environment, and active project manifest permissions.
///
/// When `only_explicit` is true, the environment configuration (including
/// `VAELJS_POLICY`) and all manifest layers are ignored entirely, so only the
/// explicit CLI layer and CLI policy path are used; an explicit CLI `--policy`
/// is retained.
///
/// When false, CLI and environment grants union and their denies override.
/// Manifest rules depend on `manifest_mode`:
/// - [`ManifestPermissionMode::CeilingOnly`]: every explicit manifest `allow`
///   layer strictly intersects the effective grants (`allow: []` caps at none),
///   while an omitted `allow` adds only manifest denies.
/// - [`ManifestPermissionMode::ActiveLocal`]: when the launcher supplied no
///   positive allow rules (CLI `--allow-*`, `VAELJS_ALLOW_*`, or
///   `--allow-all`), manifest `allow` rules grant for local project runs,
///   intersected against launcher denies. When explicit launcher allow
///   rules are present, manifest allows intersect with the explicit ceiling
///   instead of widening it. Multiple manifest layers always intersect
///   (a workspace member can never widen the workspace root), and an
///   explicit empty `allow: []` caps at none; every deny from the CLI,
///   environment, or manifest still overrides.
///
/// # Errors
///
/// Returns [`PermissionError::LimitExceeded`] when combining layers would
/// exceed the per-layer rule count or rule-text limit, or
/// [`PermissionError::InvalidTarget`] when a composed layer contains a host
/// path selector that does not match the host platform.
pub fn compose_cli_permissions(
    inputs: LauncherPermissionInputs,
) -> Result<ResolvedLauncherPermissions, PermissionError> {
    let LauncherPermissionInputs {
        only_explicit,
        env_config,
        manifest_mode,
        manifest_layers,
        cli_layer,
        cli_policy,
    } = inputs;

    let (policy, policy_path) = if only_explicit {
        (PermissionPolicy::from_layer(cli_layer)?, cli_policy)
    } else {
        let mut base = cli_layer;
        base = base.union_with(&env_config.layer)?;
        let mut ceilings = Vec::new();
        match manifest_mode {
            ManifestPermissionMode::CeilingOnly => {
                for manifest_layer in manifest_layers {
                    base = base.union_with(&manifest_layer.deny)?;
                    if let Some(allow) = manifest_layer.allow {
                        ceilings.push(allow);
                    }
                }
            }
            ManifestPermissionMode::ActiveLocal => {
                // Explicit launcher allows (CLI `--allow-*` /
                // `VAELJS_ALLOW_*` / `--allow-all`) form a ceiling that
                // manifest allows can only narrow, never widen. A launcher
                // layer carrying only denies is not an allow ceiling, so
                // active manifest allows still grant underneath it.
                let explicit_has_allow = base.has_allow();
                let mut manifest_allows: Vec<PermissionLayer> = Vec::new();
                for manifest_layer in manifest_layers {
                    base = base.union_with(&manifest_layer.deny)?;
                    if let Some(allow) = manifest_layer.allow {
                        manifest_allows.push(allow);
                    }
                }
                if explicit_has_allow {
                    ceilings.push(base);
                    ceilings.extend(manifest_allows);
                    // The explicit ceiling (plus every merged deny) is a
                    // frozen layer; the local identity layer adds no grant
                    // of its own, so the effective grant is exactly the
                    // intersection of launcher and manifest allows.
                    let local = PermissionLayer::identity();
                    let policy = PermissionPolicy::from_layers(ceilings, local)?;
                    let policy_path = cli_policy.or(env_config.policy_path);
                    return Ok(ResolvedLauncherPermissions {
                        policy,
                        policy_path,
                        only_explicit,
                    });
                }
                if !manifest_allows.is_empty() {
                    // No explicit launcher allow: the manifest layers grant,
                    // intersected with each other (every layer is a ceiling,
                    // so a workspace member can never widen the root) and
                    // with every launcher/manifest deny merged into the
                    // identity local layer.
                    ceilings.extend(manifest_allows);
                    base = PermissionLayer::identity().union_with(&base)?;
                }
            }
        }
        let policy = PermissionPolicy::from_layers(ceilings, base)?;
        let policy_path = cli_policy.or(env_config.policy_path);
        (policy, policy_path)
    };

    Ok(ResolvedLauncherPermissions {
        policy,
        policy_path,
        only_explicit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_env_keys_match_case_insensitively_and_reject_duplicates() {
        let base = Path::new("/work");
        let error = parse_env_permissions_on(
            [("VAELJS_ALLOW_ENV", "read"), ("vaeljs_allow_env", "write")],
            base,
            Platform::Windows,
        )
        .expect_err("duplicate case-insensitive key on Windows");
        assert_eq!(error, PermissionError::InvalidCombination);

        let config =
            parse_env_permissions_on([("vaeljs_allow_env", "read")], base, Platform::Windows)
                .expect("recognized case-insensitively on Windows");
        assert!(config.has_any_rule);
    }
}
