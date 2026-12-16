//! Validated permission rules and the strict CLI flag grammar.

use std::fmt;
use std::path::Path;

use super::matcher::{Selector, validate_base};
use super::types::{
    Effect, EnvVerb, MAX_RULE_TEXT_BYTES, PermissionDomain, PermissionError, Verb, VerbSet,
};

/// A validated permission rule.
///
/// A domain rule carries one effect, a domain, a non-empty verb set (with the
/// `env:read` -> `read,list` shorthand already expanded), and an optional
/// typed selector. `--allow-all` and `--deny-all` are represented by the
/// universal rule form.
#[derive(Clone)]
pub struct PermissionRule {
    pub(crate) effect: Effect,
    pub(crate) kind: RuleKind,
    pub(crate) text_bytes: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum RuleKind {
    All,
    Domain {
        domain: PermissionDomain,
        verbs: VerbSet,
        selector: Option<Selector>,
    },
}

impl fmt::Debug for PermissionRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            RuleKind::All => f
                .debug_struct("PermissionRule")
                .field("effect", &self.effect)
                .field("universal", &true)
                .field("text_bytes", &self.text_bytes)
                .finish(),
            RuleKind::Domain {
                domain,
                verbs,
                selector,
            } => f
                .debug_struct("PermissionRule")
                .field("effect", &self.effect)
                .field("domain", domain)
                .field("verbs", &verbs.len())
                .field("has_selector", &selector.is_some())
                .field("text_bytes", &self.text_bytes)
                .finish(),
        }
    }
}

impl PartialEq for PermissionRule {
    fn eq(&self, other: &Self) -> bool {
        self.effect == other.effect
            && match (&self.kind, &other.kind) {
                (RuleKind::All, RuleKind::All) => true,
                (
                    RuleKind::Domain {
                        domain: left_domain,
                        verbs: left_verbs,
                        selector: left_selector,
                    },
                    RuleKind::Domain {
                        domain: right_domain,
                        verbs: right_verbs,
                        selector: right_selector,
                    },
                ) => {
                    left_domain == right_domain
                        && left_verbs == right_verbs
                        && left_selector == right_selector
                }
                _ => false,
            }
    }
}

impl Eq for PermissionRule {}

/// One expanded atomic rule: one effect, exactly one verb, and one target
/// selector (or any target).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AtomicRule {
    pub(crate) effect: Effect,
    pub(crate) verb: Verb,
    pub(crate) selector: Option<Selector>,
}

impl PermissionRule {
    /// Parses a rule from typed Rust parts.
    ///
    /// `base` must be an absolute path and is used to anchor relative
    /// filesystem/addon selector payloads. `None` selector means any target.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidBase`], [`PermissionError::InvalidVerb`],
    /// [`PermissionError::InvalidTarget`], [`PermissionError::InvalidCombination`],
    /// or [`PermissionError::LimitExceeded`].
    pub fn parse(
        effect: Effect,
        domain: PermissionDomain,
        verbs: &[Verb],
        selector: Option<&str>,
        base: &Path,
    ) -> Result<Self, PermissionError> {
        validate_base(base)?;
        if verbs.is_empty() {
            return Err(PermissionError::InvalidVerb);
        }
        let mut set = VerbSet::empty(domain);
        let mut seen = Vec::with_capacity(verbs.len());
        for &verb in verbs {
            if verb.domain() != domain {
                return Err(PermissionError::InvalidVerb);
            }
            if seen.contains(&verb) {
                return Err(PermissionError::InvalidVerb);
            }
            seen.push(verb);
            set.insert(verb);
        }
        // `env=read` is shorthand for read+list for both effects.
        if domain == PermissionDomain::Env && set.contains(Verb::Env(EnvVerb::Read)) {
            set.insert(Verb::Env(EnvVerb::List));
        }
        let selector = match selector {
            Some(spec) => {
                let expanded: Vec<Verb> = set.iter().collect();
                Some(Selector::parse_for_verbs(domain, spec, base, &expanded)?)
            }
            None => None,
        };
        let text_bytes = canonical_domain_text(effect, domain, &set, &selector)
            .map(|text| text.len())
            .unwrap_or_else(|| 64);
        let kind = RuleKind::Domain {
            domain,
            verbs: set,
            selector,
        };
        if text_bytes > MAX_RULE_TEXT_BYTES {
            return Err(PermissionError::LimitExceeded);
        }
        Ok(Self {
            effect,
            kind,
            text_bytes,
        })
    }

    /// Parses one §3.1 CLI permission flag.
    ///
    /// Supported forms include `--allow-all`, `--deny-all`, bare domain flags,
    /// verb lists, `*`, and one `@kind:payload` selector. The first `@` starts
    /// the selector; later `@`, `:`, `,` and `=` characters belong to the
    /// payload.
    ///
    /// # Errors
    ///
    /// Returns the same validation errors as [`Self::parse`], plus
    /// [`PermissionError::InvalidCombination`] for malformed flag grammar.
    pub fn parse_flag(flag: &str, base: &Path) -> Result<Self, PermissionError> {
        validate_base(base)?;
        if flag.len() > MAX_RULE_TEXT_BYTES {
            return Err(PermissionError::LimitExceeded);
        }
        if flag.is_empty() || flag.contains('\0') || flag.chars().any(char::is_control) {
            return Err(PermissionError::InvalidCombination);
        }
        let Some(rest) = flag.strip_prefix("--") else {
            return Err(PermissionError::InvalidCombination);
        };
        let Some((effect_text, tail)) = rest.split_once('-') else {
            return Err(PermissionError::InvalidCombination);
        };
        if effect_text.is_empty() || tail.is_empty() {
            return Err(PermissionError::InvalidCombination);
        }
        let effect = Effect::parse(effect_text)?;

        if tail == "all" {
            return Ok(Self {
                effect,
                kind: RuleKind::All,
                text_bytes: flag.len(),
            });
        }
        if tail.starts_with("all") {
            // Covers `--allow-all=...`, `--allow-all@...`, and lookalikes.
            return Err(PermissionError::InvalidCombination);
        }

        let domain_end = tail.find(['=', '@']).unwrap_or(tail.len());
        let domain_text = &tail[..domain_end];
        let domain = PermissionDomain::parse(domain_text)?;
        let remainder = &tail[domain_end..];

        if remainder.is_empty() {
            let verbs = VerbSet::all(domain);
            let text = canonical_domain_text(effect, domain, &verbs, &None)
                .map(|text| text.len())
                .unwrap_or(flag.len());
            return Ok(Self {
                effect,
                kind: RuleKind::Domain {
                    domain,
                    verbs,
                    selector: None,
                },
                text_bytes: text,
            });
        }

        if remainder.starts_with('@') {
            // Grammar requires `= verbs @ selector`; a selector cannot appear
            // without a verb list.
            return Err(PermissionError::InvalidCombination);
        }
        let Some(after_equals) = remainder.strip_prefix('=') else {
            return Err(PermissionError::InvalidCombination);
        };
        let (verbs_text, selector_text) = match after_equals.find('@') {
            Some(index) => (&after_equals[..index], Some(&after_equals[index + 1..])),
            None => (after_equals, None),
        };
        if verbs_text.is_empty() {
            return Err(PermissionError::InvalidCombination);
        }
        let mut set = VerbSet::empty(domain);
        let mut seen = Vec::new();
        if verbs_text == "*" {
            set = VerbSet::all(domain);
        } else {
            if verbs_text.contains('*') {
                return Err(PermissionError::InvalidVerb);
            }
            for raw_verb in verbs_text.split(',') {
                if raw_verb.is_empty() {
                    return Err(PermissionError::InvalidVerb);
                }
                let verb = domain.parse_verb(raw_verb)?;
                if seen.contains(&verb) {
                    return Err(PermissionError::InvalidVerb);
                }
                seen.push(verb);
                set.insert(verb);
            }
        }
        if domain == PermissionDomain::Env && set.contains(Verb::Env(EnvVerb::Read)) {
            set.insert(Verb::Env(EnvVerb::List));
        }
        let selector = match selector_text {
            Some(spec) => {
                if spec.is_empty() {
                    return Err(PermissionError::InvalidTarget);
                }
                let expanded: Vec<Verb> = set.iter().collect();
                Some(Selector::parse_for_verbs(domain, spec, base, &expanded)?)
            }
            None => None,
        };
        let text_bytes = canonical_domain_text(effect, domain, &set, &selector)
            .map(|text| text.len())
            .unwrap_or(flag.len());
        if text_bytes > MAX_RULE_TEXT_BYTES {
            return Err(PermissionError::LimitExceeded);
        }
        Ok(Self {
            effect,
            kind: RuleKind::Domain {
                domain,
                verbs: set,
                selector,
            },
            text_bytes,
        })
    }

    /// Returns the rule effect.
    #[must_use]
    pub const fn effect(&self) -> Effect {
        self.effect
    }

    /// Returns whether this is a universal `--allow-all` rule.
    #[must_use]
    pub const fn is_allow_all(&self) -> bool {
        matches!((self.effect, &self.kind), (Effect::Allow, RuleKind::All))
    }

    /// Returns whether this is a universal `--deny-all` veto.
    #[must_use]
    pub const fn is_deny_all(&self) -> bool {
        matches!((self.effect, &self.kind), (Effect::Deny, RuleKind::All))
    }

    /// Returns the rule's domain, or `None` for `--allow-all`/`--deny-all`.
    #[must_use]
    pub const fn domain(&self) -> Option<PermissionDomain> {
        match &self.kind {
            RuleKind::All => None,
            RuleKind::Domain { domain, .. } => Some(*domain),
        }
    }

    /// Returns the expanded verb set, or `None` for a universal rule.
    #[must_use]
    pub const fn verbs(&self) -> Option<VerbSet> {
        match &self.kind {
            RuleKind::All => None,
            RuleKind::Domain { verbs, .. } => Some(*verbs),
        }
    }

    /// Returns the selector, if any.
    #[must_use]
    pub const fn selector(&self) -> Option<&Selector> {
        match &self.kind {
            RuleKind::All => None,
            RuleKind::Domain { selector, .. } => selector.as_ref(),
        }
    }

    /// Returns the number of expanded atomic rules represented by this rule.
    #[must_use]
    pub fn expanded_len(&self) -> usize {
        match &self.kind {
            RuleKind::All => 1,
            RuleKind::Domain { verbs, .. } => verbs.len() as usize,
        }
    }

    /// Returns the approximated canonical rule text size in bytes.
    #[must_use]
    pub const fn text_bytes(&self) -> usize {
        self.text_bytes
    }

    pub(crate) fn expanded_atomic_rules(&self) -> Vec<AtomicRule> {
        match &self.kind {
            RuleKind::All => Vec::new(),
            RuleKind::Domain {
                verbs, selector, ..
            } => verbs
                .iter()
                .map(|verb| AtomicRule {
                    effect: self.effect,
                    verb,
                    selector: selector.clone(),
                })
                .collect(),
        }
    }
}

fn canonical_domain_text(
    effect: Effect,
    domain: PermissionDomain,
    verbs: &VerbSet,
    selector: &Option<Selector>,
) -> Option<String> {
    let mut out = String::new();
    out.push_str("--");
    out.push_str(effect.as_str());
    out.push('-');
    out.push_str(domain.as_str());
    if *verbs != VerbSet::all(domain) || selector.is_some() {
        out.push('=');
        if *verbs == VerbSet::all(domain) {
            out.push('*');
        } else {
            let names: Vec<&str> = verbs.iter().map(|verb| verb.name()).collect();
            // Use short verb names after the domain prefix.
            let short: Vec<&str> = names
                .iter()
                .map(|name| name.split_once(':').map_or(*name, |(_, verb)| verb))
                .collect();
            out.push_str(&short.join(","));
        }
        if let Some(selector) = selector {
            out.push('@');
            out.push_str(&selector.to_string());
        }
    }
    Some(out)
}

impl fmt::Display for PermissionRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            RuleKind::All => write!(f, "--{}-all", self.effect.as_str()),
            RuleKind::Domain {
                domain,
                verbs,
                selector,
            } => {
                let text = canonical_domain_text(self.effect, *domain, verbs, selector)
                    .unwrap_or_default();
                f.write_str(&text)
            }
        }
    }
}

/// Parses one CLI permission flag.
///
/// # Errors
///
/// Returns any validation error from [`PermissionRule::parse_flag`].
pub fn parse_cli_permission_flag(
    flag: &str,
    base: &Path,
) -> Result<PermissionRule, PermissionError> {
    PermissionRule::parse_flag(flag, base)
}

/// Parses an ordered sequence of CLI permission flags.
///
/// # Errors
///
/// Returns the first flag validation error.
pub fn parse_cli_permission_flags<'a>(
    flags: impl IntoIterator<Item = &'a str>,
    base: &Path,
) -> Result<Vec<PermissionRule>, PermissionError> {
    flags
        .into_iter()
        .map(|flag| PermissionRule::parse_flag(flag, base))
        .collect()
}
