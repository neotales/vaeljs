//! Immutable policy composition, query evaluation, runtime revocation, and
//! lock/seal state.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use super::matcher::{
    Candidate, CanonicalNpmPath, CanonicalPath, CanonicalVfsPath, EnvCandidate, EnvSelector,
    FfiCandidate, FfiSelector, FsCandidate, FsSelector, HostPattern, NativeCandidate,
    NativeSelector, NetCandidate, NetHost, NetSelector, PathFlavor, Platform, RunCandidate,
    RunSelector, Selector, SysCandidate, SysSelector, candidate_from_event, cidr_contains,
    normalize_ip_for_match, validate_base,
};
use super::rule::{AtomicRule, PermissionRule, RuleKind};
use super::types::{
    DecisionBy, Effect, EnvVerb, Image, MAX_REVOCATIONS, MAX_RULE_TEXT_BYTES, MAX_RULES_PER_LAYER,
    Namespace, PermissionDecision, PermissionDenied, PermissionDescriptor, PermissionDomain,
    PermissionError, PermissionEvent, PermissionHook, PermissionObserver, PermissionState, SysVerb,
    Verb,
};

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// An immutable set of expanded rules for one layer.
///
/// A closed set (the default) has no grants and therefore allows nothing.
/// `allow_all()` sets a universal grant; `deny_all()` sets an absolute veto.
/// Any matching deny always wins over any matching allow.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PermissionSet {
    allow: Vec<AtomicRule>,
    deny: Vec<AtomicRule>,
    allow_all: bool,
    deny_all: bool,
    text_bytes: usize,
}

impl fmt::Debug for PermissionSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PermissionSet")
            .field("allow_rules", &self.allow.len())
            .field("deny_rules", &self.deny.len())
            .field("allow_all", &self.allow_all)
            .field("deny_all", &self.deny_all)
            .field("text_bytes", &self.text_bytes)
            .finish()
    }
}

impl PermissionSet {
    /// Creates a closed set with no grants and no deny rules.
    #[must_use]
    pub fn closed() -> Self {
        Self::default()
    }

    /// Creates an unconstrained identity set (universal grant, no vetoes).
    #[must_use]
    pub fn identity() -> Self {
        Self {
            allow: Vec::new(),
            deny: Vec::new(),
            allow_all: true,
            deny_all: false,
            text_bytes: 0,
        }
    }

    /// Creates a universal grant set.
    #[must_use]
    pub fn allow_all() -> Self {
        Self::identity()
    }

    /// Creates an absolute-veto set.
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            allow: Vec::new(),
            deny: Vec::new(),
            allow_all: false,
            deny_all: true,
            text_bytes: 0,
        }
    }

    /// Adds one validated rule, expanding it into atomic rules and enforcing
    /// per-layer rule-count and rule-text bounds.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::LimitExceeded`] when adding the rule would
    /// exceed [`MAX_RULES_PER_LAYER`] or [`MAX_RULE_TEXT_BYTES`].
    pub fn with_rule(mut self, rule: PermissionRule) -> Result<Self, PermissionError> {
        self.insert_rule(rule)?;
        Ok(self)
    }

    fn insert_rule(&mut self, rule: PermissionRule) -> Result<bool, PermissionError> {
        match &rule.kind {
            RuleKind::All => {
                let changed = match rule.effect {
                    Effect::Allow => {
                        if self.allow_all {
                            false
                        } else {
                            self.allow_all = true;
                            true
                        }
                    }
                    Effect::Deny => {
                        if self.deny_all {
                            false
                        } else {
                            self.deny_all = true;
                            true
                        }
                    }
                };
                if changed {
                    if self.text_bytes.saturating_add(rule.text_bytes) > MAX_RULE_TEXT_BYTES {
                        return Err(PermissionError::LimitExceeded);
                    }
                    self.text_bytes += rule.text_bytes;
                }
                Ok(changed)
            }
            RuleKind::Domain { .. } => {
                let atomics = rule.expanded_atomic_rules();
                let mut additions: Vec<AtomicRule> = Vec::new();
                for atomic in atomics {
                    // A universal grant/veto makes same-effect atomic rules
                    // redundant and idempotent.
                    if atomic.effect == Effect::Allow && self.allow_all {
                        continue;
                    }
                    if atomic.effect == Effect::Deny && self.deny_all {
                        continue;
                    }
                    let already = match atomic.effect {
                        Effect::Allow => self.allow.iter().any(|existing| existing == &atomic),
                        Effect::Deny => self.deny.iter().any(|existing| existing == &atomic),
                    };
                    if already || additions.contains(&atomic) {
                        continue;
                    }
                    additions.push(atomic);
                }
                if additions.is_empty() {
                    return Ok(false);
                }
                let new_count = self.allow.len() + self.deny.len() + additions.len();
                if new_count > MAX_RULES_PER_LAYER {
                    return Err(PermissionError::LimitExceeded);
                }
                if self.text_bytes.saturating_add(rule.text_bytes) > MAX_RULE_TEXT_BYTES {
                    return Err(PermissionError::LimitExceeded);
                }
                for atomic in additions {
                    match atomic.effect {
                        Effect::Allow => self.allow.push(atomic),
                        Effect::Deny => self.deny.push(atomic),
                    }
                }
                self.text_bytes += rule.text_bytes;
                Ok(true)
            }
        }
    }

    /// Returns the number of stored expanded atomic rules.
    #[must_use]
    pub fn rule_count(&self) -> usize {
        self.allow.len() + self.deny.len()
    }

    /// Returns whether this set has no stored atomic rules and no universal flags.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rule_count() == 0 && !self.allow_all && !self.deny_all
    }

    /// Returns whether a universal grant is present.
    #[must_use]
    pub const fn has_allow_all(&self) -> bool {
        self.allow_all
    }

    /// Returns whether any positive allow grant (universal or atomic) is
    /// present in this set.
    #[must_use]
    pub fn has_allow(&self) -> bool {
        self.allow_all || !self.allow.is_empty()
    }

    /// Returns whether this set carries a positive atomic allow rule for
    /// `domain` (a universal grant alone does not count).
    #[must_use]
    pub fn has_positive_domain(&self, domain: super::types::PermissionDomain) -> bool {
        self.allow.iter().any(|rule| rule.verb.domain() == domain)
    }

    /// Returns whether an absolute deny-all veto is present.
    #[must_use]
    pub const fn has_deny_all(&self) -> bool {
        self.deny_all
    }

    /// Returns whether this layer unconditionally allows every effect.
    #[must_use]
    pub fn is_unrestricted(&self) -> bool {
        self.allow_all && !self.deny_all && self.deny.is_empty()
    }

    fn allows(&self, verb: Verb, candidate: &Candidate, platform: Platform) -> bool {
        if self.allow_all {
            return true;
        }
        self.allow.iter().any(|rule| {
            rule.verb == verb
                && rule
                    .selector
                    .as_ref()
                    .is_none_or(|selector| selector.matches_candidate(candidate, platform))
        })
    }

    fn denies(&self, verb: Verb, candidate: &Candidate, platform: Platform) -> bool {
        if self.deny_all {
            return true;
        }
        self.deny.iter().any(|rule| {
            rule.verb == verb
                && rule
                    .selector
                    .as_ref()
                    .is_none_or(|selector| selector.matches_candidate(candidate, platform))
        })
    }

    fn allow_coverage(&self, verb: Verb, selector: Option<&Selector>) -> bool {
        if self.allow_all {
            return true;
        }
        self.allow
            .iter()
            .any(|rule| rule.verb == verb && selectors_intersect(rule.selector.as_ref(), selector))
    }

    fn deny_covers(&self, verb: Verb, selector: Option<&Selector>) -> bool {
        if self.deny_all {
            return true;
        }
        self.deny.iter().any(|rule| {
            rule.verb == verb && selector_covers_scope(rule.selector.as_ref(), selector)
        })
    }

    fn deny_intersects(&self, verb: Verb, selector: Option<&Selector>) -> bool {
        if self.deny_all {
            return true;
        }
        self.deny
            .iter()
            .any(|rule| rule.verb == verb && selectors_intersect(rule.selector.as_ref(), selector))
    }

    fn has_unresolved_ip_deny(&self, verb: Verb) -> bool {
        self.deny
            .iter()
            .any(|rule| rule.verb == verb && selector_targets_unresolved_ip(rule.selector.as_ref()))
    }

    fn validate_for_platform(&self, platform: Platform) -> Result<(), PermissionError> {
        for rule in self.allow.iter().chain(&self.deny) {
            if let Some(selector) = &rule.selector {
                selector.validate_for_platform(platform)?;
            }
        }
        Ok(())
    }

    fn union_with(&self, other: &Self) -> Result<Self, PermissionError> {
        let mut merged = self.clone();
        merged.allow_all |= other.allow_all;
        merged.deny_all |= other.deny_all;
        for rule in &other.allow {
            if !merged.allow.contains(rule) {
                merged.allow.push(rule.clone());
            }
        }
        for rule in &other.deny {
            if !merged.deny.contains(rule) {
                merged.deny.push(rule.clone());
            }
        }
        if merged.allow.len() + merged.deny.len() > MAX_RULES_PER_LAYER {
            return Err(PermissionError::LimitExceeded);
        }
        let text_bytes = merged.text_bytes.saturating_add(other.text_bytes);
        if text_bytes > MAX_RULE_TEXT_BYTES {
            return Err(PermissionError::LimitExceeded);
        }
        merged.text_bytes = text_bytes;
        Ok(merged)
    }
}

/// One immutable permission layer (allow ceiling plus deny vetoes).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PermissionLayer {
    set: PermissionSet,
}

impl fmt::Debug for PermissionLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PermissionLayer").field(&self.set).finish()
    }
}

impl PermissionLayer {
    /// Creates a closed layer with no grants.
    #[must_use]
    pub fn closed() -> Self {
        Self {
            set: PermissionSet::closed(),
        }
    }

    /// Creates an unconstrained identity layer.
    #[must_use]
    pub fn identity() -> Self {
        Self {
            set: PermissionSet::identity(),
        }
    }

    /// Creates a universal-grant layer.
    #[must_use]
    pub fn allow_all() -> Self {
        Self {
            set: PermissionSet::allow_all(),
        }
    }

    /// Creates an absolute-veto layer.
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            set: PermissionSet::deny_all(),
        }
    }

    /// Builds from an existing set.
    #[must_use]
    pub fn from_set(set: PermissionSet) -> Self {
        Self { set }
    }

    /// Returns the underlying set.
    #[must_use]
    pub fn as_set(&self) -> &PermissionSet {
        &self.set
    }

    /// Consumes the layer and returns its set.
    #[must_use]
    pub fn into_set(self) -> PermissionSet {
        self.set
    }

    /// Adds one validated rule to this layer.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::LimitExceeded`] on bound overflow.
    pub fn with_rule(self, rule: PermissionRule) -> Result<Self, PermissionError> {
        Ok(Self {
            set: self.set.with_rule(rule)?,
        })
    }

    /// Inserts one validated rule into this layer in place.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::LimitExceeded`] on bound overflow.
    pub fn insert_rule(&mut self, rule: PermissionRule) -> Result<(), PermissionError> {
        self.set.insert_rule(rule).map(|_| ())
    }

    /// Returns the stored atomic rule count.
    #[must_use]
    pub fn rule_count(&self) -> usize {
        self.set.rule_count()
    }

    /// Returns whether this layer has no rules and no universal flags.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    /// Returns whether a universal grant is present.
    #[must_use]
    pub const fn has_allow_all(&self) -> bool {
        self.set.has_allow_all()
    }

    /// Returns whether any positive allow grant (universal or atomic) is
    /// present in this layer.
    #[must_use]
    pub fn has_allow(&self) -> bool {
        self.set.has_allow()
    }

    /// Returns whether this layer carries a positive atomic allow rule for
    /// `domain` (a universal grant alone does not count).
    #[must_use]
    pub fn has_positive_domain(&self, domain: super::types::PermissionDomain) -> bool {
        self.set.has_positive_domain(domain)
    }

    /// Returns whether an absolute veto is present.
    #[must_use]
    pub const fn has_deny_all(&self) -> bool {
        self.set.has_deny_all()
    }

    /// Returns whether this layer allows every effect unconditionally.
    #[must_use]
    pub fn is_unrestricted(&self) -> bool {
        self.set.is_unrestricted()
    }

    /// Validates that every host path selector in this layer matches `platform`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when a host path selector
    /// uses the opposite platform's path flavor.
    pub fn validate_for_platform(&self, platform: Platform) -> Result<(), PermissionError> {
        self.set.validate_for_platform(platform)
    }

    fn allows(&self, verb: Verb, candidate: &Candidate, platform: Platform) -> bool {
        self.set.allows(verb, candidate, platform)
    }

    fn denies(&self, verb: Verb, candidate: &Candidate, platform: Platform) -> bool {
        self.set.denies(verb, candidate, platform)
    }

    pub(crate) fn union_with(&self, other: &Self) -> Result<Self, PermissionError> {
        Ok(Self {
            set: self.set.union_with(&other.set)?,
        })
    }
}

/// An immutable permission policy: a local layer intersected with zero or more
/// frozen ceilings, plus unioned denies.
///
/// `PermissionPolicy::default()` equals [`Self::deny_all`] (closed).
/// `PermissionPolicy::allow_all()` carries a universal grant and reports
/// [`Self::is_unrestricted_fast_path`].
#[derive(Clone, PartialEq, Eq)]
pub struct PermissionPolicy {
    ceilings: Vec<PermissionLayer>,
    local: PermissionLayer,
    platform: Platform,
}

impl fmt::Debug for PermissionPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PermissionPolicy")
            .field("ceilings", &self.ceilings.len())
            .field("local", &self.local)
            .field("platform", &self.platform)
            .finish()
    }
}

impl Default for PermissionPolicy {
    fn default() -> Self {
        Self::deny_all()
    }
}

impl PermissionPolicy {
    /// Creates a policy with a universal grant and no restrictions.
    #[must_use]
    pub fn allow_all() -> Self {
        Self {
            ceilings: Vec::new(),
            local: PermissionLayer::allow_all(),
            platform: Platform::host(),
        }
    }

    /// Creates a closed policy with no initial grants.
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            ceilings: Vec::new(),
            local: PermissionLayer::closed(),
            platform: Platform::host(),
        }
    }

    /// Builds a host-platform policy from one validated layer.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when a host path selector
    /// in `layer` does not match the host platform's path flavor.
    pub(crate) fn from_layer(layer: PermissionLayer) -> Result<Self, PermissionError> {
        let platform = Platform::host();
        layer.validate_for_platform(platform)?;
        Ok(Self {
            ceilings: Vec::new(),
            local: layer,
            platform,
        })
    }

    /// Builds a host-platform policy from ceilings and a local layer.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when any host path selector
    /// does not match the host platform's path flavor.
    pub(crate) fn from_layers(
        ceilings: Vec<PermissionLayer>,
        local: PermissionLayer,
    ) -> Result<Self, PermissionError> {
        let platform = Platform::host();
        for layer in &ceilings {
            layer.validate_for_platform(platform)?;
        }
        local.validate_for_platform(platform)?;
        Ok(Self {
            ceilings,
            local,
            platform,
        })
    }

    /// Extends this policy's local layer with one validated rule.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when a host path selector
    /// in `rule` does not match this policy's platform, or
    /// [`PermissionError::LimitExceeded`] on layer bound overflow.
    pub fn with_rule(mut self, rule: PermissionRule) -> Result<Self, PermissionError> {
        if let Some(selector) = rule.selector() {
            selector.validate_for_platform(self.platform)?;
        }
        self.local = self.local.with_rule(rule)?;
        Ok(self)
    }

    /// Replaces this policy's local layer after validating it for this
    /// policy's platform.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when a host path selector
    /// in `layer` does not match this policy's platform.
    pub fn with_layer(mut self, layer: PermissionLayer) -> Result<Self, PermissionError> {
        layer.validate_for_platform(self.platform)?;
        self.local = layer;
        Ok(self)
    }

    /// Appends one frozen ceiling after validating it for this policy's
    /// platform.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when a host path selector
    /// in `ceiling` does not match this policy's platform.
    pub fn with_ceiling(mut self, ceiling: PermissionLayer) -> Result<Self, PermissionError> {
        ceiling.validate_for_platform(self.platform)?;
        self.ceilings.push(ceiling);
        Ok(self)
    }

    /// Intersects two policies, freezing both inputs as immutable ceilings and
    /// starting a fresh unrestricted identity local layer.
    ///
    /// Later rules added to the result can only narrow the intersection
    /// (denies) and can never widen either input's ceilings.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when the two policies target
    /// different platforms or when either contains a host path selector whose
    /// flavor does not match its platform.
    pub fn intersect(self, ceiling: Self) -> Result<Self, PermissionError> {
        if self.platform != ceiling.platform {
            return Err(PermissionError::InvalidTarget);
        }
        let platform = self.platform;
        self.validate_for_platform(platform)?;
        ceiling.validate_for_platform(platform)?;
        let mut ceilings = self.ceilings;
        ceilings.push(self.local);
        ceilings.extend(ceiling.ceilings);
        ceilings.push(ceiling.local);
        Ok(Self {
            ceilings,
            local: PermissionLayer::identity(),
            platform,
        })
    }

    /// Iterates all layers in evaluation order (frozen ceilings then local).
    pub fn layers(&self) -> impl Iterator<Item = &PermissionLayer> {
        self.ceilings.iter().chain(std::iter::once(&self.local))
    }

    /// Returns the number of frozen ceilings.
    #[must_use]
    pub fn ceiling_count(&self) -> usize {
        self.ceilings.len()
    }

    /// Returns the local layer.
    #[must_use]
    pub fn local_layer(&self) -> &PermissionLayer {
        &self.local
    }

    /// Returns the platform this policy is validated for.
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Returns whether this policy is the sealed unconditional unrestricted
    /// `--allow-all` fast path (no restrictions, denies, or narrower ceilings).
    #[must_use]
    pub fn is_unrestricted_fast_path(&self) -> bool {
        self.layers().all(PermissionLayer::is_unrestricted)
    }

    /// Validates that every host path selector in every layer matches
    /// `platform`.
    ///
    /// Mismatched flavors would produce inert allow or deny selectors, so
    /// callers constructing a policy for an explicitly known platform should
    /// fail closed with this check.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when any rule contains a
    /// host path selector whose flavor does not match `platform`.
    pub fn validate_for_platform(&self, platform: Platform) -> Result<(), PermissionError> {
        for layer in self.layers() {
            layer.validate_for_platform(platform)?;
        }
        Ok(())
    }

    /// Returns this policy associated with `platform` after validating every
    /// host path selector flavor against it.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when any rule contains a
    /// host path selector whose flavor does not match `platform`.
    pub fn with_platform(mut self, platform: Platform) -> Result<Self, PermissionError> {
        self.validate_for_platform(platform)?;
        self.platform = platform;
        Ok(self)
    }

    /// Evaluates one concrete permission event against this static policy.
    ///
    /// Malformed events fail closed as a denial. This never invokes hooks or
    /// performs I/O and returns no reusable capability.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionDenied`] for a veto, a missing grant, or a
    /// malformed event.
    pub fn evaluate(&self, event: &PermissionEvent) -> Result<(), PermissionDenied> {
        let platform = self.platform;
        let verb = event.verb();
        let Some(candidate) = candidate_from_event(event, platform).ok() else {
            return Err(PermissionDenied {
                verb,
                by: DecisionBy::Rules,
                operation: event.operation.clone(),
            });
        };
        self.evaluate_candidate(verb, &candidate, platform, &event.operation)
    }

    pub(crate) fn evaluate_candidate(
        &self,
        verb: Verb,
        candidate: &Candidate,
        platform: Platform,
        operation: &str,
    ) -> Result<(), PermissionDenied> {
        if verb.domain() != candidate.domain() {
            return Err(PermissionDenied {
                verb,
                by: DecisionBy::Rules,
                operation: operation.to_owned(),
            });
        }
        for layer in self.layers() {
            if layer.denies(verb, candidate, platform) {
                return Err(PermissionDenied {
                    verb,
                    by: DecisionBy::Rules,
                    operation: operation.to_owned(),
                });
            }
        }
        for layer in self.layers() {
            if !layer.allows(verb, candidate, platform) {
                return Err(PermissionDenied {
                    verb,
                    by: DecisionBy::Rules,
                    operation: operation.to_owned(),
                });
            }
        }
        Ok(())
    }

    /// Side-effect-free query of one domain/verb/selector scope.
    ///
    /// Exact normalized queries return [`PermissionState::Granted`] or
    /// [`PermissionState::Denied`]. Partial scopes and unresolved authorizers
    /// return [`PermissionState::Conditional`] unless unconditionally allowed
    /// or proven impossible.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError`] for an invalid base, verb, or selector.
    pub fn query(
        &self,
        domain: PermissionDomain,
        verb: Option<Verb>,
        selector: Option<&str>,
        base: &Path,
    ) -> Result<PermissionState, PermissionError> {
        let (verbs, parsed_selector) = parse_query_target(domain, verb, selector, base)?;
        let platform = self.platform;
        let mut states = Vec::with_capacity(verbs.len());
        for check_verb in &verbs {
            states.push(self.query_verb(*check_verb, parsed_selector.as_ref(), platform)?);
        }
        Ok(combine_states(states))
    }

    fn query_verb(
        &self,
        verb: Verb,
        selector: Option<&Selector>,
        platform: Platform,
    ) -> Result<PermissionState, PermissionError> {
        let exact = selector.is_some_and(selector_is_exact);
        if exact {
            let selector = selector.expect("checked");
            let Some(candidate) = candidate_from_selector(verb, selector) else {
                return Ok(PermissionState::Conditional);
            };
            let mut allowed = true;
            for layer in self.layers() {
                if layer.denies(verb, &candidate, platform) {
                    return Ok(PermissionState::Denied);
                }
            }
            for layer in self.layers() {
                if !layer.allows(verb, &candidate, platform) {
                    allowed = false;
                    break;
                }
            }
            if !allowed {
                return Ok(PermissionState::Denied);
            }
            if candidate_is_unresolved_hostname(&candidate)
                && self
                    .layers()
                    .any(|layer| layer.set.has_unresolved_ip_deny(verb))
            {
                return Ok(PermissionState::Conditional);
            }
            return Ok(PermissionState::Granted);
        }

        // Scope query (tree/glob/wildcard/cidr/omitted target/omitted verb).
        for layer in self.layers() {
            if layer.set.deny_covers(verb, selector) {
                return Ok(PermissionState::Denied);
            }
        }
        let mut all_covered = true;
        let mut any_deny_intersects = false;
        for layer in self.layers() {
            if !layer.set.allow_coverage(verb, selector) {
                all_covered = false;
                break;
            }
            if layer.set.deny_intersects(verb, selector) {
                any_deny_intersects = true;
            }
        }
        if !all_covered {
            return Ok(PermissionState::Denied);
        }
        let all_layers_unrestricted = self.layers().all(PermissionLayer::is_unrestricted);
        if all_layers_unrestricted && !any_deny_intersects {
            return Ok(PermissionState::Granted);
        }
        Ok(PermissionState::Conditional)
    }
}

fn candidate_is_unresolved_hostname(candidate: &Candidate) -> bool {
    match candidate {
        Candidate::Net(candidate) => {
            candidate
                .host
                .as_ref()
                .is_some_and(|host| matches!(host, NetHost::Name(_)))
                && candidate.ip.is_none()
        }
        _ => false,
    }
}

fn selector_targets_unresolved_ip(selector: Option<&Selector>) -> bool {
    matches!(
        selector,
        Some(Selector::Net(NetSelector::Cidr { .. }))
            | Some(Selector::Net(NetSelector::Host {
                host: HostPattern::Ip(_),
                ..
            }))
            | Some(Selector::Net(NetSelector::Name(HostPattern::Ip(_))))
    )
}

fn combine_states(states: Vec<PermissionState>) -> PermissionState {
    if states.is_empty() {
        return PermissionState::Denied;
    }
    if states
        .iter()
        .all(|state| *state == PermissionState::Granted)
    {
        PermissionState::Granted
    } else if states.iter().all(|state| *state == PermissionState::Denied) {
        PermissionState::Denied
    } else {
        PermissionState::Conditional
    }
}

fn parse_query_target(
    domain: PermissionDomain,
    verb: Option<Verb>,
    selector: Option<&str>,
    base: &Path,
) -> Result<(Vec<Verb>, Option<Selector>), PermissionError> {
    validate_base(base)?;
    if let Some(verb) = verb
        && verb.domain() != domain
    {
        return Err(PermissionError::InvalidVerb);
    }
    let verbs: Vec<Verb> = match verb {
        Some(verb) => vec![verb],
        None => domain.verbs().to_vec(),
    };
    let parsed_selector = match selector {
        Some(spec) => Some(Selector::parse_for_verbs(domain, spec, base, &verbs)?),
        None => None,
    };
    Ok((verbs, parsed_selector))
}

fn selector_is_exact(selector: &Selector) -> bool {
    match selector {
        Selector::Env(selector) => matches!(selector, EnvSelector::Key(_)),
        Selector::Fs(selector) => matches!(
            selector,
            FsSelector::Path(_) | FsSelector::VPath(_) | FsSelector::Npm(_)
        ),
        Selector::Net(selector) => match selector {
            NetSelector::Name(HostPattern::Exact(_) | HostPattern::Ip(_)) => true,
            NetSelector::Name(HostPattern::Wildcard(_)) => false,
            NetSelector::Host { host, port } => {
                !matches!(host, HostPattern::Wildcard(_)) && port.is_some()
            }
            NetSelector::Cidr { .. } => false,
            NetSelector::Ipc(_) => true,
        },
        Selector::Run(_) | Selector::Ffi(_) | Selector::Native(_) | Selector::Sys(_) => true,
    }
}

fn candidate_from_selector(verb: Verb, selector: &Selector) -> Option<Candidate> {
    if selector.domain() != verb.domain() {
        return None;
    }
    match selector {
        Selector::Env(EnvSelector::Key(key)) => {
            Some(Candidate::Env(EnvCandidate { key: key.clone() }))
        }
        Selector::Env(EnvSelector::Glob(_)) => None,
        Selector::Fs(FsSelector::Path(path)) => Some(Candidate::Fs(FsCandidate {
            namespace: Namespace::Host,
            host: Some(path.clone()),
            virtual_path: None,
            npm_path: None,
        })),
        Selector::Fs(FsSelector::Tree(_)) => None,
        Selector::Fs(FsSelector::VPath(path)) => Some(Candidate::Fs(FsCandidate {
            namespace: Namespace::Virtual,
            host: None,
            virtual_path: Some(path.clone()),
            npm_path: None,
        })),
        Selector::Fs(FsSelector::VTree(_)) => None,
        Selector::Fs(FsSelector::Npm(path)) => Some(Candidate::Fs(FsCandidate {
            namespace: Namespace::Npm,
            host: None,
            virtual_path: None,
            npm_path: Some(path.clone()),
        })),
        Selector::Fs(FsSelector::NpmTree(_)) => None,
        Selector::Net(NetSelector::Name(pattern)) => {
            if verb != Verb::Net(super::types::NetVerb::Dns) {
                return None;
            }
            match pattern {
                HostPattern::Exact(name) => Some(Candidate::Net(NetCandidate {
                    verb: super::types::NetVerb::Dns,
                    host: Some(NetHost::Name(name.clone())),
                    ip: None,
                    port: None,
                    ipc_path: None,
                })),
                HostPattern::Ip(ip) => Some(Candidate::Net(NetCandidate {
                    verb: super::types::NetVerb::Dns,
                    host: Some(NetHost::Ip(*ip)),
                    ip: Some(normalize_ip_for_match(*ip)),
                    port: None,
                    ipc_path: None,
                })),
                HostPattern::Wildcard(_) => None,
            }
        }
        Selector::Net(NetSelector::Host { host, port }) => {
            let port = (*port)?;
            if matches!(host, HostPattern::Wildcard(_)) {
                return None;
            }
            let (candidate_host, ip) = match host {
                HostPattern::Exact(name) => (NetHost::Name(name.clone()), None),
                HostPattern::Ip(ip) => (NetHost::Ip(*ip), Some(normalize_ip_for_match(*ip))),
                HostPattern::Wildcard(_) => return None,
            };
            let verb_net = match verb {
                Verb::Net(net_verb) => net_verb,
                _ => return None,
            };
            Some(Candidate::Net(NetCandidate {
                verb: verb_net,
                host: Some(candidate_host),
                ip,
                port: Some(port),
                ipc_path: None,
            }))
        }
        Selector::Net(NetSelector::Cidr { .. }) => None,
        Selector::Net(NetSelector::Ipc(path)) => Some(Candidate::Net(NetCandidate {
            verb: super::types::NetVerb::Ipc,
            host: None,
            ip: None,
            port: None,
            ipc_path: Some(path.clone()),
        })),
        Selector::Run(RunSelector::Bin(path)) => Some(Candidate::Run(RunCandidate {
            verb: match verb {
                Verb::Run(run_verb) => run_verb,
                _ => return None,
            },
            executable: Some(path.clone()),
            pid: None,
            entry: None,
        })),
        Selector::Run(RunSelector::Pid(pid)) => Some(Candidate::Run(RunCandidate {
            verb: super::types::RunVerb::Kill,
            executable: None,
            pid: Some(*pid),
            entry: None,
        })),
        Selector::Run(RunSelector::Entry(entry)) => Some(Candidate::Run(RunCandidate {
            verb: super::types::RunVerb::Worker,
            executable: None,
            pid: None,
            entry: Some(*entry),
        })),
        Selector::Ffi(FfiSelector::Lib(path)) => Some(Candidate::Ffi(FfiCandidate {
            verb: match verb {
                Verb::Ffi(ffi_verb) => ffi_verb,
                _ => return None,
            },
            image: Image::Library,
            path: Some(path.clone()),
        })),
        Selector::Ffi(FfiSelector::Image(image)) => Some(Candidate::Ffi(FfiCandidate {
            verb: match verb {
                Verb::Ffi(ffi_verb) => ffi_verb,
                _ => return None,
            },
            image: *image,
            path: None,
        })),
        Selector::Native(NativeSelector::Addon(path)) => {
            Some(Candidate::Native(NativeCandidate { path: path.clone() }))
        }
        Selector::Sys(SysSelector::Resource(resource)) => Some(Candidate::Sys(SysCandidate {
            verb: match verb {
                Verb::Sys(sys_verb) => sys_verb,
                _ => return None,
            },
            resource: Some(*resource),
            module: None,
            export: None,
        })),
        Selector::Sys(SysSelector::Op { specifier, export }) => {
            Some(Candidate::Sys(SysCandidate {
                verb: SysVerb::Host,
                resource: None,
                module: Some(specifier.clone()),
                export: Some(export.clone()),
            }))
        }
    }
}

fn selectors_intersect(left: Option<&Selector>, right: Option<&Selector>) -> bool {
    match (left, right) {
        (None, _) | (_, None) => true,
        (Some(left), Some(right)) => selector_intersects_one(left, right),
    }
}

fn selector_intersects_one(left: &Selector, right: &Selector) -> bool {
    if left.domain() != right.domain() {
        return false;
    }
    match (left, right) {
        (Selector::Env(left), Selector::Env(right)) => match (left, right) {
            (EnvSelector::Key(a), EnvSelector::Key(b)) => a == b,
            (EnvSelector::Key(key), EnvSelector::Glob(pattern))
            | (EnvSelector::Glob(pattern), EnvSelector::Key(key)) => {
                EnvSelector::Glob(pattern.clone())
                    .matches_on(key, Platform::host())
                    .unwrap_or(false)
            }
            (EnvSelector::Glob(_), EnvSelector::Glob(_)) => true,
        },
        (Selector::Fs(left), Selector::Fs(right)) => match (left, right) {
            (FsSelector::Path(a), FsSelector::Path(b)) => a == b,
            (FsSelector::Path(path), FsSelector::Tree(root))
            | (FsSelector::Tree(root), FsSelector::Path(path)) => path.is_descendant_or_equal(root),
            (FsSelector::Tree(a), FsSelector::Tree(b)) => {
                a.is_descendant_or_equal(b) || b.is_descendant_or_equal(a)
            }
            (FsSelector::VPath(a), FsSelector::VPath(b)) => a == b,
            (FsSelector::VPath(path), FsSelector::VTree(root))
            | (FsSelector::VTree(root), FsSelector::VPath(path)) => {
                path.is_descendant_or_equal(root)
            }
            (FsSelector::VTree(a), FsSelector::VTree(b)) => {
                a.is_descendant_or_equal(b) || b.is_descendant_or_equal(a)
            }
            (FsSelector::Npm(a), FsSelector::Npm(b)) => a == b,
            (FsSelector::Npm(path), FsSelector::NpmTree(root))
            | (FsSelector::NpmTree(root), FsSelector::Npm(path)) => {
                path.is_descendant_or_equal(root)
            }
            (FsSelector::NpmTree(a), FsSelector::NpmTree(b)) => {
                a.is_descendant_or_equal(b) || b.is_descendant_or_equal(a)
            }
            _ => false,
        },
        (Selector::Net(left), Selector::Net(right)) => net_selectors_intersect(left, right),
        (Selector::Run(left), Selector::Run(right)) => match (left, right) {
            (RunSelector::Bin(a), RunSelector::Bin(b)) => a == b,
            (RunSelector::Pid(a), RunSelector::Pid(b)) => a == b,
            (RunSelector::Entry(a), RunSelector::Entry(b)) => a == b,
            _ => false,
        },
        (Selector::Ffi(left), Selector::Ffi(right)) => match (left, right) {
            (FfiSelector::Lib(a), FfiSelector::Lib(b)) => a == b,
            (FfiSelector::Image(a), FfiSelector::Image(b)) => a == b,
            (FfiSelector::Lib(_), FfiSelector::Image(Image::Library))
            | (FfiSelector::Image(Image::Library), FfiSelector::Lib(_)) => true,
            _ => false,
        },
        (
            Selector::Native(NativeSelector::Addon(a)),
            Selector::Native(NativeSelector::Addon(b)),
        ) => a == b,
        (Selector::Sys(left), Selector::Sys(right)) => match (left, right) {
            (SysSelector::Resource(a), SysSelector::Resource(b)) => a == b,
            (
                SysSelector::Op {
                    specifier: a_spec,
                    export: a_export,
                },
                SysSelector::Op {
                    specifier: b_spec,
                    export: b_export,
                },
            ) => a_spec == b_spec && a_export == b_export,
            _ => false,
        },
        _ => false,
    }
}

fn net_selectors_intersect(left: &NetSelector, right: &NetSelector) -> bool {
    match (left, right) {
        (NetSelector::Name(a), NetSelector::Name(b)) => host_patterns_intersect(a, b),
        (NetSelector::Ipc(a), NetSelector::Ipc(b)) => ipc_paths_equal(a, b),
        (
            NetSelector::Host {
                host: left_host,
                port: left_port,
            },
            NetSelector::Host {
                host: right_host,
                port: right_port,
            },
        ) => {
            let ports_compatible = match (left_port, right_port) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            ports_compatible && host_patterns_intersect(left_host, right_host)
        }
        (NetSelector::Host { host, .. }, NetSelector::Cidr { network, prefix })
        | (NetSelector::Cidr { network, prefix }, NetSelector::Host { host, .. }) => match host {
            HostPattern::Ip(ip) => cidr_contains(*network, *prefix, *ip),
            _ => true,
        },
        (
            NetSelector::Cidr {
                network: a,
                prefix: a_prefix,
            },
            NetSelector::Cidr {
                network: b,
                prefix: b_prefix,
            },
        ) => cidr_contains(*a, *a_prefix, *b) || cidr_contains(*b, *b_prefix, *a),
        _ => false,
    }
}

fn host_patterns_intersect(left: &HostPattern, right: &HostPattern) -> bool {
    match (left, right) {
        (HostPattern::Exact(a), HostPattern::Exact(b)) => a == b,
        (HostPattern::Exact(name), HostPattern::Wildcard(pattern))
        | (HostPattern::Wildcard(pattern), HostPattern::Exact(name)) => {
            HostPattern::Wildcard(pattern.clone()).matches_name(name)
        }
        (HostPattern::Wildcard(a), HostPattern::Wildcard(b)) => a == b,
        (HostPattern::Ip(a), HostPattern::Ip(b)) => {
            normalize_ip_for_match(*a) == normalize_ip_for_match(*b)
        }
        _ => false,
    }
}

fn ipc_paths_equal(left: &str, right: &str) -> bool {
    const PREFIX: &str = r"\\.\pipe\";
    let is_pipe = |path: &str| {
        path.len() >= PREFIX.len()
            && path.as_bytes()[..PREFIX.len()].eq_ignore_ascii_case(PREFIX.as_bytes())
    };
    if is_pipe(left) && is_pipe(right) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn selector_covers_scope(deny: Option<&Selector>, query: Option<&Selector>) -> bool {
    let Some(deny) = deny else {
        return true;
    };
    let Some(query) = query else {
        return false;
    };
    if deny == query {
        return true;
    }
    match (deny, query) {
        (Selector::Fs(deny), Selector::Fs(query)) => match (deny, query) {
            (FsSelector::Tree(root), FsSelector::Tree(inner)) => inner.is_descendant_or_equal(root),
            (FsSelector::VTree(root), FsSelector::VTree(inner)) => {
                inner.is_descendant_or_equal(root)
            }
            (FsSelector::NpmTree(root), FsSelector::NpmTree(inner)) => {
                inner.is_descendant_or_equal(root)
            }
            _ => false,
        },
        (
            Selector::Net(NetSelector::Host {
                host: deny_host,
                port: deny_port,
            }),
            Selector::Net(NetSelector::Host {
                host: query_host,
                port: query_port,
            }),
        ) => {
            let port_covers = deny_port.is_none() || deny_port == query_port;
            port_covers && host_patterns_intersect(deny_host, query_host)
        }
        (
            Selector::Net(NetSelector::Cidr {
                network: deny_net,
                prefix: deny_prefix,
            }),
            Selector::Net(NetSelector::Cidr {
                network: query_net,
                prefix: query_prefix,
            }),
        ) => *query_prefix >= *deny_prefix && cidr_contains(*deny_net, *deny_prefix, *query_net),
        (Selector::Net(NetSelector::Ipc(deny)), Selector::Net(NetSelector::Ipc(query))) => {
            ipc_paths_equal(deny, query)
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// PermissionEngine
// ---------------------------------------------------------------------------

struct EngineState {
    locked: bool,
    sealed: bool,
    revocation_enabled: bool,
    revocations: Vec<AtomicRule>,
    hooks: Vec<Arc<dyn PermissionHook>>,
    observers: Vec<Arc<dyn PermissionObserver>>,
    revision: u64,
}

struct EngineInner {
    policy: PermissionPolicy,
    state: Mutex<EngineState>,
    /// Parent engine for worker-child narrowing overlays created by
    /// [`PermissionEngine::child_overlay`]. `None` for root engines.
    parent: Option<Arc<PermissionEngine>>,
}

impl EngineInner {
    fn is_unrestricted_fast_path_with(&self, state: &EngineState) -> bool {
        self.policy.is_unrestricted_fast_path()
            && !state.revocation_enabled
            && state.locked
            && state.sealed
            && state.revocations.is_empty()
            && state.hooks.is_empty()
            && state.observers.is_empty()
            && self
                .parent
                .as_ref()
                .is_none_or(|parent| parent.is_unrestricted_fast_path())
    }
}

/// Builder for a [`PermissionEngine`] that configures construction-only state
/// before the engine is irreversibly locked.
#[derive(Clone)]
pub struct PermissionEngineBuilder {
    policy: PermissionPolicy,
    platform: Option<Platform>,
    revocation: Option<bool>,
    hooks: Vec<Arc<dyn PermissionHook>>,
    observers: Vec<Arc<dyn PermissionObserver>>,
}

impl fmt::Debug for PermissionEngineBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PermissionEngineBuilder")
            .field("policy", &self.policy)
            .field("platform", &self.platform)
            .field("revocation", &self.revocation)
            .field("hooks", &self.hooks.len())
            .field("observers", &self.observers.len())
            .finish()
    }
}

impl PermissionEngineBuilder {
    /// Creates a builder from an immutable policy.
    #[must_use]
    pub fn new(policy: PermissionPolicy) -> Self {
        Self {
            policy,
            platform: None,
            revocation: None,
            hooks: Vec::new(),
            observers: Vec::new(),
        }
    }

    /// Targets `platform` when validating and building the engine.
    ///
    /// When unset, the engine uses [`PermissionPolicy::platform`].
    #[must_use]
    pub fn with_platform(mut self, platform: Platform) -> Self {
        self.platform = Some(platform);
        self
    }

    /// Opts the engine into checked, revocable dispatch.
    #[must_use]
    pub fn with_revocation(mut self, enabled: bool) -> Self {
        self.revocation = Some(enabled);
        self
    }

    /// Alias for [`Self::with_revocation`].
    #[must_use]
    pub fn with_revocation_enabled(self, enabled: bool) -> Self {
        self.with_revocation(enabled)
    }

    /// Appends a trusted synchronous Rust authorizer hook.
    #[must_use]
    pub fn with_hook<H: PermissionHook>(mut self, hook: H) -> Self {
        self.hooks.push(Arc::new(hook));
        self
    }

    /// Appends a best-effort audit observer.
    #[must_use]
    pub fn with_observer<O: PermissionObserver>(mut self, observer: O) -> Self {
        self.observers.push(Arc::new(observer));
        self
    }

    /// Validates platform selector consistency and builds an irreversibly
    /// locked engine.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when any host path selector
    /// does not match the target platform, or when the policy cannot be
    /// associated with that platform.
    pub fn try_build(self) -> Result<PermissionEngine, PermissionError> {
        let target = self.platform.unwrap_or_else(|| self.policy.platform());
        let policy = self.policy.with_platform(target)?;
        Ok(Self::assemble(
            policy,
            self.revocation,
            self.hooks,
            self.observers,
        ))
    }

    /// Builds an irreversibly locked engine, failing closed to a closed
    /// `deny_all` policy if the policy is inconsistent with its platform.
    ///
    /// Prefer [`Self::try_build`] when the caller needs the validation error.
    #[must_use]
    pub fn build(self) -> PermissionEngine {
        match self.try_build() {
            Ok(engine) => engine,
            Err(_) => Self::assemble(PermissionPolicy::deny_all(), None, Vec::new(), Vec::new()),
        }
    }

    fn assemble(
        policy: PermissionPolicy,
        revocation: Option<bool>,
        hooks: Vec<Arc<dyn PermissionHook>>,
        observers: Vec<Arc<dyn PermissionObserver>>,
    ) -> PermissionEngine {
        let fast_path = policy.is_unrestricted_fast_path();
        let has_hooks = !hooks.is_empty() || !observers.is_empty();
        let revocation_enabled = match revocation {
            Some(enabled) => enabled,
            None => !fast_path || has_hooks,
        };
        let sealed = !revocation_enabled;
        PermissionEngine {
            inner: Arc::new(EngineInner {
                policy,
                state: Mutex::new(EngineState {
                    locked: true,
                    sealed,
                    revocation_enabled,
                    revocations: Vec::new(),
                    hooks,
                    observers,
                    revision: 0,
                }),
                parent: None,
            }),
        }
    }
}

/// Engine-neutral runtime permission engine with monotonic revocation and a
/// lock/seal state machine.
///
/// Clones share the same revocation store, revision, hooks, observers, and
/// lock/seal state. [`Self::lock`] and [`Self::seal`] are irreversible across
/// every clone.
#[derive(Clone)]
pub struct PermissionEngine {
    inner: Arc<EngineInner>,
}

impl fmt::Debug for PermissionEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock_unpoisoned(&self.inner.state);
        f.debug_struct("PermissionEngine")
            .field(
                "unrestricted_fast_path",
                &self.inner.is_unrestricted_fast_path_with(&state),
            )
            .field("locked", &state.locked)
            .field("sealed", &state.sealed)
            .field("revision", &state.revision)
            .field("revocations", &state.revocations.len())
            .finish_non_exhaustive()
    }
}

impl PermissionEngine {
    /// Creates a builder for an engine from an immutable policy.
    #[must_use]
    pub fn builder(policy: PermissionPolicy) -> PermissionEngineBuilder {
        PermissionEngineBuilder::new(policy)
    }

    /// Creates an engine from an immutable policy, validating selector flavors
    /// against [`PermissionPolicy::platform`] and failing closed to a closed
    /// policy on mismatch.
    ///
    /// Every guest starts locked. Scoped policies start revocable; the
    /// unrestricted `allow_all` fast path starts sealed.
    #[must_use]
    pub fn new(policy: PermissionPolicy) -> Self {
        Self::builder(policy).build()
    }

    /// Attempts to create an engine from an immutable policy after validating
    /// selector flavors against [`PermissionPolicy::platform`].
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when any host path selector
    /// does not match the policy platform.
    pub fn try_new(policy: PermissionPolicy) -> Result<Self, PermissionError> {
        Self::builder(policy).try_build()
    }

    /// Creates an engine with the unrestricted `allow_all` fast path policy.
    #[must_use]
    pub fn allow_all() -> Self {
        Self::new(PermissionPolicy::allow_all())
    }

    /// Creates an engine with the closed `deny_all` policy.
    #[must_use]
    pub fn deny_all() -> Self {
        Self::new(PermissionPolicy::deny_all())
    }

    /// Creates the sealed unrestricted `allow_all` engine (the default).
    #[must_use]
    pub fn default_engine() -> Self {
        Self::allow_all()
    }

    /// Alias for [`Self::new`], validating selector flavors against the policy
    /// platform and failing closed on mismatch.
    #[must_use]
    pub fn from_policy(policy: PermissionPolicy) -> Self {
        Self::new(policy)
    }

    /// Alias for [`Self::try_new`].
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when any host path selector
    /// does not match the policy platform.
    pub fn try_from_policy(policy: PermissionPolicy) -> Result<Self, PermissionError> {
        Self::try_new(policy)
    }

    /// Creates a narrowing child overlay engine for a worker isolate.
    ///
    /// The child shares the parent's immutable policy but owns independent
    /// revocation, lock, and seal state: evaluation and queries consult the
    /// ancestor chain recursively, so an ancestor deny or revocation always
    /// blocks the child, while `revoke_scope` and `seal` on the child mutate
    /// only the child (never the parent or siblings). `revision()`
    /// incorporates ancestor revisions so a parent revocation immediately
    /// invalidates child caches. An overlay of the sealed `allow_all` fast
    /// path itself qualifies for the fast path.
    #[must_use]
    pub fn child_overlay(self: &Arc<Self>) -> Arc<Self> {
        let parent_fast_path = self.is_unrestricted_fast_path();
        let revocation_enabled = !parent_fast_path;
        Arc::new(Self {
            inner: Arc::new(EngineInner {
                policy: self.inner.policy.clone(),
                state: Mutex::new(EngineState {
                    locked: true,
                    sealed: !revocation_enabled,
                    revocation_enabled,
                    revocations: Vec::new(),
                    hooks: Vec::new(),
                    observers: Vec::new(),
                    revision: 0,
                }),
                parent: Some(Arc::clone(self)),
            }),
        })
    }

    /// Attempts to opt a not-yet-locked engine into checked revocation.
    ///
    /// Engines created by [`Self::new`] or [`PermissionEngineBuilder::build`]
    /// are already locked, so this returns [`PermissionError::Locked`]. Use
    /// [`Self::builder`] with [`PermissionEngineBuilder::with_revocation`] to
    /// choose revocation at construction time.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::Locked`] when the engine is locked or sealed.
    pub fn try_with_revocation(self, enabled: bool) -> Result<Self, PermissionError> {
        let mut state = lock_unpoisoned(&self.inner.state);
        if state.locked || state.sealed {
            return Err(PermissionError::locked());
        }
        state.revocation_enabled = enabled;
        state.sealed = !enabled;
        drop(state);
        Ok(self)
    }

    /// Alias for [`Self::try_with_revocation`].
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::Locked`] when the engine is locked or sealed.
    pub fn try_with_revocation_enabled(self, enabled: bool) -> Result<Self, PermissionError> {
        self.try_with_revocation(enabled)
    }

    /// Attempts to append a hook to a not-yet-locked engine.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::Locked`] when the engine is locked or sealed.
    pub fn try_with_hook<H: PermissionHook>(self, hook: H) -> Result<Self, PermissionError> {
        let mut state = lock_unpoisoned(&self.inner.state);
        if state.locked || state.sealed {
            return Err(PermissionError::locked());
        }
        state.hooks.push(Arc::new(hook));
        if self.inner.policy.is_unrestricted_fast_path() {
            state.revocation_enabled = true;
            state.sealed = false;
        }
        drop(state);
        Ok(self)
    }

    /// Attempts to append an observer to a not-yet-locked engine.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::Locked`] when the engine is locked or sealed.
    pub fn try_with_observer<O: PermissionObserver>(
        self,
        observer: O,
    ) -> Result<Self, PermissionError> {
        let mut state = lock_unpoisoned(&self.inner.state);
        if state.locked || state.sealed {
            return Err(PermissionError::locked());
        }
        state.observers.push(Arc::new(observer));
        if self.inner.policy.is_unrestricted_fast_path() {
            state.revocation_enabled = true;
            state.sealed = false;
        }
        drop(state);
        Ok(self)
    }

    /// Returns the immutable root policy.
    #[must_use]
    pub fn policy(&self) -> &PermissionPolicy {
        &self.inner.policy
    }

    /// Locks listener membership. Idempotent and irreversible; revocation
    /// remains possible until [`Self::seal`].
    pub fn lock(&self) {
        let mut state = lock_unpoisoned(&self.inner.state);
        state.locked = true;
    }

    /// Seals revocation locally. Idempotent and irreversible; implies lock.
    pub fn seal(&self) {
        let mut state = lock_unpoisoned(&self.inner.state);
        state.locked = true;
        state.sealed = true;
    }

    /// Returns whether listener membership is locked.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        lock_unpoisoned(&self.inner.state).locked
    }

    /// Returns whether revocation is sealed.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        lock_unpoisoned(&self.inner.state).sealed
    }

    /// Returns the monotonic revision counter.
    ///
    /// For a child overlay this is the saturating sum of the child's own
    /// revision and every ancestor revision, so an ancestor `revoke`
    /// immediately advances the child's revision.
    #[must_use]
    pub fn revision(&self) -> u64 {
        let own = lock_unpoisoned(&self.inner.state).revision;
        self.inner
            .parent
            .as_ref()
            .map_or(own, |parent| own.saturating_add(parent.revision()))
    }

    /// Returns the revision as a decimal string (JS-safe representation).
    #[must_use]
    pub fn revision_string(&self) -> String {
        self.revision().to_string()
    }

    /// Returns whether this engine qualifies for the sealed zero-overhead
    /// unrestricted fast path.
    #[must_use]
    pub fn is_unrestricted_fast_path(&self) -> bool {
        let state = lock_unpoisoned(&self.inner.state);
        self.inner.is_unrestricted_fast_path_with(&state)
    }

    /// Appends an explicit deny revocation for the described scope.
    ///
    /// Repeated identical revocations are idempotent and do not advance the
    /// revision. Revocation remains possible after [`Self::lock`], but fails
    /// with [`PermissionError::Sealed`] after [`Self::seal`]. Seal and
    /// revocation are serialized under the same state mutex, so no revocation
    /// can land after a successful seal returns.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::Sealed`],
    /// [`PermissionError::InvalidBase`], selector validation errors, or
    /// [`PermissionError::LimitExceeded`] when the revocation cap is exceeded.
    /// Capacity exhaustion leaves every existing revocation intact and never
    /// reports success.
    pub fn revoke(
        &self,
        descriptor: &PermissionDescriptor,
        base: &Path,
    ) -> Result<PermissionState, PermissionError> {
        let mut state = lock_unpoisoned(&self.inner.state);
        if state.sealed || !state.revocation_enabled {
            return Err(PermissionError::Sealed);
        }
        validate_base(base)?;
        let domain = descriptor.domain;
        if let Some(verb) = descriptor.verb
            && verb.domain() != domain
        {
            return Err(PermissionError::InvalidVerb);
        }
        let mut verbs: Vec<Verb> = match descriptor.verb {
            Some(verb) => vec![verb],
            None => domain.verbs().to_vec(),
        };
        // `env:read` revocation also removes listing.
        if domain == PermissionDomain::Env
            && verbs.contains(&Verb::Env(EnvVerb::Read))
            && !verbs.contains(&Verb::Env(EnvVerb::List))
        {
            verbs.push(Verb::Env(EnvVerb::List));
        }
        let target_platform = self.inner.policy.platform();
        let selector = match descriptor.target.as_deref() {
            Some(spec) => {
                let selector = Selector::parse_for_verbs(domain, spec, base, &verbs)?;
                selector.validate_for_platform(target_platform)?;
                Some(selector)
            }
            None => None,
        };
        let rules: Vec<AtomicRule> = verbs
            .into_iter()
            .map(|verb| AtomicRule {
                effect: Effect::Deny,
                verb,
                selector: selector.clone(),
            })
            .collect();
        let mut additions = Vec::new();
        for rule in rules {
            if !state.revocations.contains(&rule) && !additions.contains(&rule) {
                additions.push(rule);
            }
        }
        if additions.is_empty() {
            return Ok(PermissionState::Denied);
        }
        if state.revocations.len().saturating_add(additions.len()) > MAX_REVOCATIONS {
            return Err(PermissionError::LimitExceeded);
        }
        state.revocations.extend(additions);
        state.revision = state.revision.saturating_add(1);
        Ok(PermissionState::Denied)
    }

    /// Convenience revocation of one domain/verb/selector descriptor.
    ///
    /// # Errors
    ///
    /// See [`Self::revoke`].
    pub fn revoke_scope(
        &self,
        domain: PermissionDomain,
        verb: Option<Verb>,
        target: Option<&str>,
        base: &Path,
    ) -> Result<PermissionState, PermissionError> {
        let descriptor = PermissionDescriptor {
            domain,
            verb,
            target: target.map(str::to_owned),
        };
        self.revoke(&descriptor, base)
    }

    /// Evaluates one concrete event against policy, revocations, and hooks.
    ///
    /// A denied or malformed event fails closed with a [`PermissionDenied`].
    ///
    /// # Errors
    ///
    /// Returns [`PermissionDenied`] when the event is denied or malformed.
    pub fn evaluate(&self, event: &PermissionEvent) -> Result<(), PermissionDenied> {
        if self.is_unrestricted_fast_path() {
            return validate_event(event, self.inner.policy.platform()).map_err(|_| {
                PermissionDenied {
                    verb: event.verb(),
                    by: DecisionBy::Rules,
                    operation: event.operation.clone(),
                }
            });
        }
        let verb = event.verb();
        let operation = event.operation.clone();
        match self.decide_internal(event) {
            Ok((true, _, _)) => Ok(()),
            Ok((false, by, _)) => Err(PermissionDenied {
                verb,
                by,
                operation,
            }),
            Err(_) => Err(PermissionDenied {
                verb,
                by: DecisionBy::Rules,
                operation,
            }),
        }
    }

    /// Evaluates one event, preserving a bounded hook deny reason.
    ///
    /// Event invariants are validated even on the unrestricted fast path, so
    /// this always honors its [`PermissionError::InvalidEvent`] contract. Hot
    /// paths should check [`Self::is_unrestricted_fast_path`] directly before
    /// constructing events.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidEvent`] for malformed event metadata.
    pub fn decide(&self, event: &PermissionEvent) -> Result<PermissionDecision, PermissionError> {
        if self.is_unrestricted_fast_path() {
            validate_event(event, self.inner.policy.platform())?;
            return Ok(PermissionDecision::Allow);
        }
        let (allowed, _, reason) = self.decide_internal(event)?;
        if allowed {
            Ok(PermissionDecision::Allow)
        } else {
            Ok(PermissionDecision::Deny { reason })
        }
    }

    /// Alias for [`Self::decide`].
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidEvent`] for malformed event metadata.
    pub fn check(&self, event: &PermissionEvent) -> Result<PermissionDecision, PermissionError> {
        self.decide(event)
    }

    /// Checks a concrete request descriptor using the side-effect-free
    /// query path (never invokes hooks).
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError`] for invalid request targets or bases.
    pub fn check_request(
        &self,
        request: &super::types::PermissionRequest,
        base: &Path,
    ) -> Result<PermissionState, PermissionError> {
        if request.verb.domain() != request.domain {
            return Err(PermissionError::InvalidVerb);
        }
        self.query(
            request.domain,
            Some(request.verb),
            Some(&request.target),
            base,
        )
    }

    fn decide_internal(
        &self,
        event: &PermissionEvent,
    ) -> Result<(bool, DecisionBy, Option<String>), PermissionError> {
        let platform = self.inner.policy.platform();
        let verb = event.verb();
        let candidate = candidate_from_event(event, platform)?;
        if verb.domain() != candidate.domain() {
            return Err(PermissionError::InvalidEvent);
        }

        // Ancestor chain (worker narrowing overlay): an ancestor deny or
        // revocation always blocks the child, regardless of the child's own
        // lock/seal state.
        if let Some(parent) = &self.inner.parent {
            match parent.decide(event) {
                Ok(PermissionDecision::Allow) => {}
                Ok(PermissionDecision::Deny { reason }) => {
                    return Ok((false, DecisionBy::Rust, reason));
                }
                Err(_) => return Ok((false, DecisionBy::Rules, None)),
            }
        }

        let mut denied_stage = None;
        for layer in self.inner.policy.layers() {
            if layer.denies(verb, &candidate, platform) {
                denied_stage = Some(DecisionBy::Rules);
                break;
            }
        }
        if denied_stage.is_none() {
            for layer in self.inner.policy.layers() {
                if !layer.allows(verb, &candidate, platform) {
                    denied_stage = Some(DecisionBy::Rules);
                    break;
                }
            }
        }
        let hooks = {
            let state = lock_unpoisoned(&self.inner.state);
            if denied_stage.is_none()
                && state.revocations.iter().any(|rule| {
                    rule.verb == verb
                        && rule
                            .selector
                            .as_ref()
                            .is_none_or(|selector| selector.matches_candidate(&candidate, platform))
                })
            {
                denied_stage = Some(DecisionBy::Revocation);
            }
            state.hooks.clone()
        };
        if let Some(by) = denied_stage {
            self.emit_audit(event, false, by);
            return Ok((false, by, None));
        }

        let mut hooks_ran = false;
        for hook in hooks {
            hooks_ran = true;
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hook.decide(event)));
            match result {
                Ok(PermissionDecision::Allow) => {}
                Ok(PermissionDecision::Deny { reason }) => {
                    self.emit_audit(event, false, DecisionBy::Rust);
                    return Ok((false, DecisionBy::Rust, reason));
                }
                Err(_) => {
                    self.emit_audit(event, false, DecisionBy::Fault);
                    return Ok((false, DecisionBy::Fault, None));
                }
            }
        }
        let by = if hooks_ran {
            DecisionBy::Rust
        } else {
            DecisionBy::Rules
        };
        self.emit_audit(event, true, by);
        Ok((true, by, None))
    }

    fn emit_audit(&self, event: &PermissionEvent, allowed: bool, by: DecisionBy) {
        let observers: Vec<Arc<dyn PermissionObserver>> =
            { lock_unpoisoned(&self.inner.state).observers.clone() };
        if observers.is_empty() {
            return;
        }
        let record = super::types::PermissionAudit {
            event: event.clone(),
            allowed,
            by,
        };
        for observer in observers {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                observer.observe(&record);
            }));
        }
    }

    /// Side-effect-free query that also accounts for revocations and hooks.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError`] for invalid queries.
    pub fn query(
        &self,
        domain: PermissionDomain,
        verb: Option<Verb>,
        selector: Option<&str>,
        base: &Path,
    ) -> Result<PermissionState, PermissionError> {
        let (verbs, parsed_selector) = parse_query_target(domain, verb, selector, base)?;
        let mut state = self.inner.policy.query(domain, verb, selector, base)?;
        if state == PermissionState::Denied {
            return Ok(PermissionState::Denied);
        }

        let platform = self.inner.policy.platform();
        let engine_state = lock_unpoisoned(&self.inner.state);
        if !engine_state.revocations.is_empty() {
            for check_verb in &verbs {
                if parsed_selector.as_ref().is_some_and(selector_is_exact)
                    && let Some(candidate) = candidate_from_selector(
                        *check_verb,
                        parsed_selector.as_ref().expect("checked"),
                    )
                    && engine_state.revocations.iter().any(|rule| {
                        rule.verb == *check_verb
                            && rule.selector.as_ref().is_none_or(|selector| {
                                selector.matches_candidate(&candidate, platform)
                            })
                    })
                {
                    state = PermissionState::Denied;
                    break;
                }
                if state == PermissionState::Granted
                    && parsed_selector.as_ref().is_some_and(selector_is_exact)
                    && let Some(candidate) = candidate_from_selector(
                        *check_verb,
                        parsed_selector.as_ref().expect("checked"),
                    )
                    && candidate_is_unresolved_hostname(&candidate)
                    && engine_state.revocations.iter().any(|rule| {
                        rule.verb == *check_verb
                            && selector_targets_unresolved_ip(rule.selector.as_ref())
                    })
                {
                    state = PermissionState::Conditional;
                }
                let mut scope_denied = false;
                let mut scope_conditional = false;
                for rule in &engine_state.revocations {
                    if rule.verb != *check_verb {
                        continue;
                    }
                    if selector_covers_scope(rule.selector.as_ref(), parsed_selector.as_ref()) {
                        scope_denied = true;
                    } else if selectors_intersect(rule.selector.as_ref(), parsed_selector.as_ref())
                    {
                        scope_conditional = true;
                    }
                }
                if scope_denied {
                    state = PermissionState::Denied;
                    break;
                }
                if scope_conditional && state == PermissionState::Granted {
                    state = PermissionState::Conditional;
                }
            }
        }
        if state == PermissionState::Granted && !engine_state.hooks.is_empty() {
            state = PermissionState::Conditional;
        }
        drop(engine_state);
        // Ancestor chain: an ancestor deny blocks the child, and an
        // ancestor conditional downgrades a child grant.
        if let Some(parent) = &self.inner.parent {
            let parent_state = parent.query(domain, verb, selector, base)?;
            state = if state == PermissionState::Denied || parent_state == PermissionState::Denied {
                PermissionState::Denied
            } else if state == PermissionState::Conditional
                || parent_state == PermissionState::Conditional
            {
                PermissionState::Conditional
            } else {
                PermissionState::Granted
            };
        }
        Ok(state)
    }

    /// Evaluates a descriptor (domain + optional verb + optional selector).
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError`] for invalid descriptors.
    pub fn status(
        &self,
        descriptor: &PermissionDescriptor,
        base: &Path,
    ) -> Result<PermissionState, PermissionError> {
        self.query(
            descriptor.domain,
            descriptor.verb,
            descriptor.target.as_deref(),
            base,
        )
    }
}

impl Default for PermissionEngine {
    /// The default engine is the sealed unrestricted `allow_all` fast path.
    fn default() -> Self {
        Self::allow_all()
    }
}

fn validate_event(event: &PermissionEvent, platform: Platform) -> Result<(), PermissionError> {
    let candidate = candidate_from_event(event, platform)?;
    if event.verb().domain() != candidate.domain() {
        return Err(PermissionError::InvalidEvent);
    }
    Ok(())
}

// Minimal type anchors to keep path/flavor imports intentional in this module.
#[allow(dead_code)]
fn _path_flavor_anchor(
    _: PathFlavor,
    _: &CanonicalPath,
    _: &CanonicalVfsPath,
    _: &CanonicalNpmPath,
) {
}
