//! Core engine-neutral permission types: domains, verbs, events, errors and hooks.
//!
//! Nothing in this module depends on a JavaScript engine, I/O, or an async
//! runtime. All matching and rule evaluation is lexical and pluggable by the
//! callers in `vaeljs-core` and `vaeljs-lite-core`.

use std::fmt;
use std::net::IpAddr;

/// Stable error code for a denied permission check.
pub const VAEL_PERMISSION_DENIED_CODE: &str = "VAEL_PERMISSION_DENIED";
/// Stable error code when listener membership is locked.
pub const VAEL_PERMISSIONS_LOCKED_CODE: &str = "VAEL_PERMISSIONS_LOCKED";
/// Stable error code when JS revocation is sealed.
pub const VAEL_PERMISSIONS_SEALED_CODE: &str = "VAEL_PERMISSIONS_SEALED";
/// Stable error code for an invalid policy, flag, selector, or manifest rule.
pub const VAEL_PERMISSION_INVALID_CODE: &str = "VAEL_PERMISSION_INVALID";
/// Stable error code for a bounded policy, event, or revocation limit.
pub const VAEL_PERMISSION_LIMIT_CODE: &str = "VAEL_PERMISSION_LIMIT";

/// Maximum expanded rules accepted in one policy layer.
pub const MAX_RULES_PER_LAYER: usize = 1024;
/// Maximum UTF-8 bytes in one selector (kind tag plus payload).
pub const MAX_SELECTOR_BYTES: usize = 4096;
/// Maximum UTF-8 bytes of rule text accepted in one layer.
pub const MAX_RULE_TEXT_BYTES: usize = 256 * 1024;
/// Maximum Unicode scalar values in an env glob pattern.
pub const MAX_GLOB_SCALARS: usize = 256;
/// Maximum explicit revocation descriptors accepted by an engine.
pub const MAX_REVOCATIONS: usize = 1024;

/// A primitive permission domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PermissionDomain {
    /// Filesystem and virtual/npm path namespaces.
    Fs,
    /// Environment variables in the configured store.
    Env,
    /// DNS, TCP/UDP/TLS/QUIC sockets, and local IPC.
    Net,
    /// Local process and worker execution.
    Run,
    /// FFI image and raw memory/callback operations.
    Ffi,
    /// Native Node-API addon loading.
    Native,
    /// Registered system resources and host exports.
    Sys,
}

/// Alias for [`PermissionDomain`] matching the design document's short name.
pub type Domain = PermissionDomain;

impl PermissionDomain {
    /// Every domain in canonical order.
    pub const ALL: [Self; 7] = [
        Self::Fs,
        Self::Env,
        Self::Net,
        Self::Run,
        Self::Ffi,
        Self::Native,
        Self::Sys,
    ];

    /// Returns the lowercase wire name of the domain.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fs => "fs",
            Self::Env => "env",
            Self::Net => "net",
            Self::Run => "run",
            Self::Ffi => "ffi",
            Self::Native => "native",
            Self::Sys => "sys",
        }
    }

    /// Parses a lowercase ASCII domain name.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidDomain`] for any other spelling.
    pub fn parse(raw: &str) -> Result<Self, PermissionError> {
        match raw {
            "fs" => Ok(Self::Fs),
            "env" => Ok(Self::Env),
            "net" => Ok(Self::Net),
            "run" => Ok(Self::Run),
            "ffi" => Ok(Self::Ffi),
            "native" => Ok(Self::Native),
            "sys" => Ok(Self::Sys),
            _ => Err(PermissionError::InvalidDomain),
        }
    }

    /// Returns all verbs belonging to this domain in canonical order.
    #[must_use]
    pub fn verbs(self) -> &'static [Verb] {
        match self {
            Self::Fs => &FS_VERBS,
            Self::Env => &ENV_VERBS,
            Self::Net => &NET_VERBS,
            Self::Run => &RUN_VERBS,
            Self::Ffi => &FFI_VERBS,
            Self::Native => &NATIVE_VERBS,
            Self::Sys => &SYS_VERBS,
        }
    }

    /// Returns the full verb bitset for this domain.
    #[must_use]
    pub fn all_verb_set(self) -> VerbSet {
        VerbSet::all(self)
    }

    /// Parses a short verb name for this domain.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidVerb`] when the verb is unknown or
    /// belongs to another domain.
    pub fn parse_verb(self, name: &str) -> Result<Verb, PermissionError> {
        Verb::parse_for_domain(self, name)
    }
}

impl fmt::Display for PermissionDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whether a rule grants or vetoes matching effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Effect {
    /// Grant matching effects.
    Allow,
    /// Veto matching effects (deny overrides allow across all layers).
    Deny,
}

impl Effect {
    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }

    /// Parses `allow` or `deny`.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidCombination`] for any other spelling.
    pub fn parse(raw: &str) -> Result<Self, PermissionError> {
        match raw {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            _ => Err(PermissionError::InvalidCombination),
        }
    }
}

/// Filesystem verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum FsVerb {
    /// Read file bytes or read-only metadata.
    Read,
    /// Enumerate directory names.
    List,
    /// Create, modify, or truncate.
    Write,
    /// Unlink or replace directory entries.
    Remove,
    /// Change attributes, permissions, owners, times, or ACLs.
    Metadata,
    /// Create directory aliases/links.
    Link,
    /// Receive filesystem change notifications.
    Watch,
}

impl FsVerb {
    /// All filesystem verbs in canonical order.
    pub const ALL: [Self; 7] = [
        Self::Read,
        Self::List,
        Self::Write,
        Self::Remove,
        Self::Metadata,
        Self::Link,
        Self::Watch,
    ];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::List => "list",
            Self::Write => "write",
            Self::Remove => "remove",
            Self::Metadata => "metadata",
            Self::Link => "link",
            Self::Watch => "watch",
        }
    }

    /// Parses a filesystem verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// Environment verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum EnvVerb {
    /// Read a value or descriptor.
    Read,
    /// Enumerate variable names.
    List,
    /// Set or overwrite a variable.
    Write,
    /// Delete a variable.
    Remove,
}

impl EnvVerb {
    /// All environment verbs in canonical order.
    pub const ALL: [Self; 4] = [Self::Read, Self::List, Self::Write, Self::Remove];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::List => "list",
            Self::Write => "write",
            Self::Remove => "remove",
        }
    }

    /// Parses an environment verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// Network verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum NetVerb {
    /// Resolve a DNS question (including implicit resolution).
    Dns,
    /// Establish a byte-stream connection to a peer.
    Connect,
    /// Bind and listen on a local endpoint.
    Listen,
    /// Admit a connection on a listening local endpoint.
    Accept,
    /// Send datagrams to a remote endpoint.
    Send,
    /// Receive datagrams from a remote endpoint.
    Receive,
    /// Use a local IPC socket or named pipe.
    Ipc,
}

impl NetVerb {
    /// All network verbs in canonical order.
    pub const ALL: [Self; 7] = [
        Self::Dns,
        Self::Connect,
        Self::Listen,
        Self::Accept,
        Self::Send,
        Self::Receive,
        Self::Ipc,
    ];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::Connect => "connect",
            Self::Listen => "listen",
            Self::Accept => "accept",
            Self::Send => "send",
            Self::Receive => "receive",
            Self::Ipc => "ipc",
        }
    }

    /// Parses a network verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// Process and worker execution verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum RunVerb {
    /// Execute a resolved local executable.
    Spawn,
    /// Execute through an explicit shell or command interpreter.
    Shell,
    /// Signal a tracked live child or authorized process identity.
    Kill,
    /// Create a JavaScript worker.
    Worker,
}

impl RunVerb {
    /// All run verbs in canonical order.
    pub const ALL: [Self; 4] = [Self::Spawn, Self::Shell, Self::Kill, Self::Worker];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Spawn => "spawn",
            Self::Shell => "shell",
            Self::Kill => "kill",
            Self::Worker => "worker",
        }
    }

    /// Parses a run verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// FFI verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum FfiVerb {
    /// Open a verified library or process image.
    Open,
    /// Resolve a symbol from an opened image.
    Symbol,
    /// Invoke a symbol.
    Call,
    /// Register a callback.
    Callback,
    /// Convert or access raw memory.
    Memory,
}

impl FfiVerb {
    /// All FFI verbs in canonical order.
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::Symbol,
        Self::Call,
        Self::Callback,
        Self::Memory,
    ];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Symbol => "symbol",
            Self::Call => "call",
            Self::Callback => "callback",
            Self::Memory => "memory",
        }
    }

    /// Parses an FFI verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// Native addon verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum NativeVerb {
    /// Load a verified local Node-API image.
    Load,
}

impl NativeVerb {
    /// All native verbs in canonical order.
    pub const ALL: [Self; 1] = [Self::Load];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Load => "load",
        }
    }

    /// Parses a native verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// System resource, stream, VM, and host verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum SysVerb {
    /// Inspect a registered resource.
    Read,
    /// Change a registered resource.
    Write,
    /// Perform a privileged control action.
    Control,
    /// Read the guest stdin stream.
    Stdin,
    /// Write the guest stdout stream.
    Stdout,
    /// Write the guest stderr stream.
    Stderr,
    /// Create or evaluate a VM context.
    Vm,
    /// Access a registered host module export.
    Host,
}

impl SysVerb {
    /// All system verbs in canonical order.
    pub const ALL: [Self; 8] = [
        Self::Read,
        Self::Write,
        Self::Control,
        Self::Stdin,
        Self::Stdout,
        Self::Stderr,
        Self::Vm,
        Self::Host,
    ];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Control => "control",
            Self::Stdin => "stdin",
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
            Self::Vm => "vm",
            Self::Host => "host",
        }
    }

    /// Parses a system verb name.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.as_str() == raw)
    }
}

/// A single concrete permission verb within its domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verb {
    /// Filesystem verb.
    Fs(FsVerb),
    /// Environment verb.
    Env(EnvVerb),
    /// Network verb.
    Net(NetVerb),
    /// Process/worker verb.
    Run(RunVerb),
    /// FFI verb.
    Ffi(FfiVerb),
    /// Native addon verb.
    Native(NativeVerb),
    /// System verb.
    Sys(SysVerb),
}

const FS_VERBS: [Verb; 7] = [
    Verb::Fs(FsVerb::Read),
    Verb::Fs(FsVerb::List),
    Verb::Fs(FsVerb::Write),
    Verb::Fs(FsVerb::Remove),
    Verb::Fs(FsVerb::Metadata),
    Verb::Fs(FsVerb::Link),
    Verb::Fs(FsVerb::Watch),
];
const ENV_VERBS: [Verb; 4] = [
    Verb::Env(EnvVerb::Read),
    Verb::Env(EnvVerb::List),
    Verb::Env(EnvVerb::Write),
    Verb::Env(EnvVerb::Remove),
];
const NET_VERBS: [Verb; 7] = [
    Verb::Net(NetVerb::Dns),
    Verb::Net(NetVerb::Connect),
    Verb::Net(NetVerb::Listen),
    Verb::Net(NetVerb::Accept),
    Verb::Net(NetVerb::Send),
    Verb::Net(NetVerb::Receive),
    Verb::Net(NetVerb::Ipc),
];
const RUN_VERBS: [Verb; 4] = [
    Verb::Run(RunVerb::Spawn),
    Verb::Run(RunVerb::Shell),
    Verb::Run(RunVerb::Kill),
    Verb::Run(RunVerb::Worker),
];
const FFI_VERBS: [Verb; 5] = [
    Verb::Ffi(FfiVerb::Open),
    Verb::Ffi(FfiVerb::Symbol),
    Verb::Ffi(FfiVerb::Call),
    Verb::Ffi(FfiVerb::Callback),
    Verb::Ffi(FfiVerb::Memory),
];
const NATIVE_VERBS: [Verb; 1] = [Verb::Native(NativeVerb::Load)];
const SYS_VERBS: [Verb; 8] = [
    Verb::Sys(SysVerb::Read),
    Verb::Sys(SysVerb::Write),
    Verb::Sys(SysVerb::Control),
    Verb::Sys(SysVerb::Stdin),
    Verb::Sys(SysVerb::Stdout),
    Verb::Sys(SysVerb::Stderr),
    Verb::Sys(SysVerb::Vm),
    Verb::Sys(SysVerb::Host),
];

impl Verb {
    /// Returns the domain of this verb.
    #[must_use]
    pub const fn domain(self) -> PermissionDomain {
        match self {
            Self::Fs(_) => PermissionDomain::Fs,
            Self::Env(_) => PermissionDomain::Env,
            Self::Net(_) => PermissionDomain::Net,
            Self::Run(_) => PermissionDomain::Run,
            Self::Ffi(_) => PermissionDomain::Ffi,
            Self::Native(_) => PermissionDomain::Native,
            Self::Sys(_) => PermissionDomain::Sys,
        }
    }

    /// Returns the canonical `domain:verb` name, for example `"fs:read"`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fs(FsVerb::Read) => "fs:read",
            Self::Fs(FsVerb::List) => "fs:list",
            Self::Fs(FsVerb::Write) => "fs:write",
            Self::Fs(FsVerb::Remove) => "fs:remove",
            Self::Fs(FsVerb::Metadata) => "fs:metadata",
            Self::Fs(FsVerb::Link) => "fs:link",
            Self::Fs(FsVerb::Watch) => "fs:watch",
            Self::Env(EnvVerb::Read) => "env:read",
            Self::Env(EnvVerb::List) => "env:list",
            Self::Env(EnvVerb::Write) => "env:write",
            Self::Env(EnvVerb::Remove) => "env:remove",
            Self::Net(NetVerb::Dns) => "net:dns",
            Self::Net(NetVerb::Connect) => "net:connect",
            Self::Net(NetVerb::Listen) => "net:listen",
            Self::Net(NetVerb::Accept) => "net:accept",
            Self::Net(NetVerb::Send) => "net:send",
            Self::Net(NetVerb::Receive) => "net:receive",
            Self::Net(NetVerb::Ipc) => "net:ipc",
            Self::Run(RunVerb::Spawn) => "run:spawn",
            Self::Run(RunVerb::Shell) => "run:shell",
            Self::Run(RunVerb::Kill) => "run:kill",
            Self::Run(RunVerb::Worker) => "run:worker",
            Self::Ffi(FfiVerb::Open) => "ffi:open",
            Self::Ffi(FfiVerb::Symbol) => "ffi:symbol",
            Self::Ffi(FfiVerb::Call) => "ffi:call",
            Self::Ffi(FfiVerb::Callback) => "ffi:callback",
            Self::Ffi(FfiVerb::Memory) => "ffi:memory",
            Self::Native(NativeVerb::Load) => "native:load",
            Self::Sys(SysVerb::Read) => "sys:read",
            Self::Sys(SysVerb::Write) => "sys:write",
            Self::Sys(SysVerb::Control) => "sys:control",
            Self::Sys(SysVerb::Stdin) => "sys:stdin",
            Self::Sys(SysVerb::Stdout) => "sys:stdout",
            Self::Sys(SysVerb::Stderr) => "sys:stderr",
            Self::Sys(SysVerb::Vm) => "sys:vm",
            Self::Sys(SysVerb::Host) => "sys:host",
        }
    }

    /// Alias for [`Self::name`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.name()
    }

    /// Parses a full `domain:verb` name.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidVerb`] for malformed names.
    pub fn parse(raw: &str) -> Result<Self, PermissionError> {
        let Some((domain, verb)) = raw.split_once(':') else {
            return Err(PermissionError::InvalidVerb);
        };
        let domain = PermissionDomain::parse(domain).map_err(|_| PermissionError::InvalidVerb)?;
        domain.parse_verb(verb)
    }

    /// Parses a short verb name for a specific domain.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidVerb`] when the verb is not part of
    /// `domain`.
    pub fn parse_for_domain(domain: PermissionDomain, raw: &str) -> Result<Verb, PermissionError> {
        let verb = match domain {
            PermissionDomain::Fs => FsVerb::parse(raw).map(Self::Fs),
            PermissionDomain::Env => EnvVerb::parse(raw).map(Self::Env),
            PermissionDomain::Net => NetVerb::parse(raw).map(Self::Net),
            PermissionDomain::Run => RunVerb::parse(raw).map(Self::Run),
            PermissionDomain::Ffi => FfiVerb::parse(raw).map(Self::Ffi),
            PermissionDomain::Native => NativeVerb::parse(raw).map(Self::Native),
            PermissionDomain::Sys => SysVerb::parse(raw).map(Self::Sys),
        };
        verb.ok_or(PermissionError::InvalidVerb)
    }
}

impl fmt::Display for Verb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

macro_rules! define_verb_set {
    ($set:ident, $verb:ident, [$($variant:ident),+ $(,)?]) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $set(u16);

        impl $set {
            /// An empty verb set.
            pub const EMPTY: Self = Self(0);
            /// A set containing every verb in this domain.
            pub const ALL: Self = Self(0 $(| (1u16 << ($verb::$variant as u8)))+);

            /// Returns the empty set.
            #[must_use]
            pub const fn empty() -> Self {
                Self::EMPTY
            }

            /// Returns the set containing every verb in this domain.
            #[must_use]
            pub const fn all() -> Self {
                Self::ALL
            }

            /// Returns a set containing only `verb`.
            #[must_use]
            pub const fn from_verb(verb: $verb) -> Self {
                Self(1u16 << (verb as u8))
            }

            /// Returns whether `verb` is in the set.
            #[must_use]
            pub const fn contains(self, verb: $verb) -> bool {
                (self.0 & (1u16 << (verb as u8))) != 0
            }

            /// Returns whether the set has no verbs.
            #[must_use]
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }

            /// Returns the union of two sets.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            /// Returns the intersection of two sets.
            #[must_use]
            pub const fn intersection(self, other: Self) -> Self {
                Self(self.0 & other.0)
            }

            /// Inserts `verb`, returning whether the set changed.
            pub fn insert(&mut self, verb: $verb) -> bool {
                let bit = 1u16 << (verb as u8);
                let changed = (self.0 & bit) == 0;
                self.0 |= bit;
                changed
            }

            /// Iterates over the verbs in this set in canonical order.
            pub fn iter(self) -> impl Iterator<Item = $verb> {
                [$( $verb::$variant ),+]
                    .into_iter()
                    .filter(move |verb| self.contains(*verb))
            }
        }

        impl From<$verb> for $set {
            fn from(verb: $verb) -> Self {
                Self::from_verb(verb)
            }
        }

        impl FromIterator<$verb> for $set {
            fn from_iter<I: IntoIterator<Item = $verb>>(iter: I) -> Self {
                let mut set = Self::EMPTY;
                for verb in iter {
                    set.insert(verb);
                }
                set
            }
        }
    };
}

define_verb_set!(
    FsVerbSet,
    FsVerb,
    [Read, List, Write, Remove, Metadata, Link, Watch]
);
define_verb_set!(EnvVerbSet, EnvVerb, [Read, List, Write, Remove]);
define_verb_set!(
    NetVerbSet,
    NetVerb,
    [Dns, Connect, Listen, Accept, Send, Receive, Ipc]
);
define_verb_set!(RunVerbSet, RunVerb, [Spawn, Shell, Kill, Worker]);
define_verb_set!(FfiVerbSet, FfiVerb, [Open, Symbol, Call, Callback, Memory]);
define_verb_set!(NativeVerbSet, NativeVerb, [Load]);
define_verb_set!(
    SysVerbSet,
    SysVerb,
    [Read, Write, Control, Stdin, Stdout, Stderr, Vm, Host]
);

/// A domain-tagged verb set used by expanded rules and policy queries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VerbSet {
    domain: PermissionDomain,
    bits: u16,
}

impl VerbSet {
    /// Creates an empty set for `domain`.
    #[must_use]
    pub const fn empty(domain: PermissionDomain) -> Self {
        Self { domain, bits: 0 }
    }

    /// Creates a full set for `domain`.
    #[must_use]
    pub const fn all(domain: PermissionDomain) -> Self {
        Self {
            domain,
            bits: match domain {
                PermissionDomain::Fs => FsVerbSet::ALL.0,
                PermissionDomain::Env => EnvVerbSet::ALL.0,
                PermissionDomain::Net => NetVerbSet::ALL.0,
                PermissionDomain::Run => RunVerbSet::ALL.0,
                PermissionDomain::Ffi => FfiVerbSet::ALL.0,
                PermissionDomain::Native => NativeVerbSet::ALL.0,
                PermissionDomain::Sys => SysVerbSet::ALL.0,
            },
        }
    }

    /// Returns the domain of this set.
    #[must_use]
    pub const fn domain(self) -> PermissionDomain {
        self.domain
    }

    /// Returns whether this set is empty.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.bits == 0
    }

    /// Returns whether `verb` is included. A verb from another domain is never
    /// included.
    #[must_use]
    pub const fn contains(self, verb: Verb) -> bool {
        if verb.domain() as u8 != self.domain as u8 {
            return false;
        }
        (self.bits & verb_bit(verb)) != 0
    }

    /// Inserts `verb`. Returns `false` if it belongs to another domain or was
    /// already present.
    pub fn insert(&mut self, verb: Verb) -> bool {
        if verb.domain() != self.domain {
            return false;
        }
        let bit = verb_bit(verb);
        let changed = (self.bits & bit) == 0;
        self.bits |= bit;
        changed
    }

    /// Returns the number of verbs in this set.
    #[must_use]
    pub const fn len(self) -> u32 {
        self.bits.count_ones()
    }

    /// Returns whether this set has no verbs.
    #[must_use]
    pub const fn is_empty_set(self) -> bool {
        self.bits == 0
    }

    /// Iterates over the verbs in canonical domain order.
    pub fn iter(self) -> impl Iterator<Item = Verb> {
        let domain = self.domain;
        let bits = self.bits;
        domain
            .verbs()
            .iter()
            .copied()
            .filter(move |verb| (bits & verb_bit(*verb)) != 0)
    }

    /// Returns the union of two sets of the same domain.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            domain: self.domain,
            bits: self.bits | other.bits,
        }
    }

    /// Returns the intersection of two sets of the same domain.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self {
            domain: self.domain,
            bits: self.bits & other.bits,
        }
    }
}

const fn verb_bit(verb: Verb) -> u16 {
    match verb {
        Verb::Fs(verb) => 1u16 << (verb as u8),
        Verb::Env(verb) => 1u16 << (verb as u8),
        Verb::Net(verb) => 1u16 << (verb as u8),
        Verb::Run(verb) => 1u16 << (verb as u8),
        Verb::Ffi(verb) => 1u16 << (verb as u8),
        Verb::Native(verb) => 1u16 << (verb as u8),
        Verb::Sys(verb) => 1u16 << (verb as u8),
    }
}

/// Policy/event failure with a stable error code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionError {
    /// The domain keyword is not one of the seven primitive domains.
    InvalidDomain,
    /// The verb keyword is unknown, duplicated, or belongs to another domain.
    InvalidVerb,
    /// The selector target is malformed or does not match its declared kind.
    InvalidTarget,
    /// The supplied base path is not absolute UTF-8.
    InvalidBase,
    /// A permission event contains a malformed or inconsistent detail.
    InvalidEvent,
    /// The flag or rule grammar is malformed or combines incompatible parts.
    InvalidCombination,
    /// The requested feature or selector form is not supported here.
    Unsupported,
    /// A configured bound (rules, selector bytes, glob scalars, text) overflowed.
    LimitExceeded,
    /// Listener membership is frozen by [`crate::permissions::PermissionEngine::lock`].
    Locked,
    /// Revocation or mutation is refused because the engine is sealed.
    Sealed,
}

/// Alias matching the design document's error enum name.
pub type PolicyError = PermissionError;

impl PermissionError {
    /// Constructs the error returned when a mutation is refused because the
    /// engine is already locked.
    #[must_use]
    pub const fn locked() -> Self {
        Self::Locked
    }

    /// Returns the stable code for this error class.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Locked => VAEL_PERMISSIONS_LOCKED_CODE,
            Self::Sealed => VAEL_PERMISSIONS_SEALED_CODE,
            Self::LimitExceeded => VAEL_PERMISSION_LIMIT_CODE,
            Self::InvalidDomain
            | Self::InvalidVerb
            | Self::InvalidTarget
            | Self::InvalidBase
            | Self::InvalidEvent
            | Self::InvalidCombination
            | Self::Unsupported => VAEL_PERMISSION_INVALID_CODE,
        }
    }

    /// Returns a static, payload-free diagnostic message.
    #[must_use]
    pub const fn message(&self) -> &'static str {
        match self {
            Self::InvalidDomain => "invalid permission domain",
            Self::InvalidVerb => "invalid permission verb",
            Self::InvalidTarget => "invalid permission selector target",
            Self::InvalidBase => "invalid permission base path",
            Self::InvalidEvent => "invalid permission event",
            Self::InvalidCombination => "invalid permission combination",
            Self::Unsupported => "unsupported permission operation",
            Self::LimitExceeded => "permission limit exceeded",
            Self::Locked => "permission listeners are locked",
            Self::Sealed => "permission revocation is sealed",
        }
    }
}

impl fmt::Display for PermissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.message())
    }
}

impl std::error::Error for PermissionError {}

/// A denied concrete effect. Sensitive selectors and target values are never
/// stored in this type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionDenied {
    /// The concrete verb that was denied.
    pub verb: Verb,
    /// Which stage produced the veto.
    pub by: DecisionBy,
    /// The host-defined operation label.
    pub operation: String,
}

impl PermissionDenied {
    /// Stable code for every permission denial.
    pub const CODE: &'static str = VAEL_PERMISSION_DENIED_CODE;

    /// Returns [`Self::CODE`].
    #[must_use]
    pub const fn code(&self) -> &'static str {
        Self::CODE
    }
}

impl fmt::Display for PermissionDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Permission denied: {}", self.verb.name())
    }
}

impl std::error::Error for PermissionDenied {}

/// Result of one policy/engine check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    /// The effect is authorized for this check only.
    Allow,
    /// The effect is vetoed.
    Deny {
        /// Optional bounded policy-private diagnostic tag.
        reason: Option<String>,
    },
}

impl PermissionDecision {
    /// Returns whether this decision allows the effect.
    #[must_use]
    pub const fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }

    /// Returns whether this decision denies the effect.
    #[must_use]
    pub const fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }
}

/// Tri-state result of a side-effect-free query.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PermissionState {
    /// The policy unconditionally allows the described primitive.
    Granted,
    /// The policy proves the primitive impossible.
    Denied,
    /// Part of the scope is allowed or an authorizer/identity is unresolved.
    Conditional,
}

impl PermissionState {
    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Denied => "denied",
            Self::Conditional => "conditional",
        }
    }
}

/// Which stage produced a decision or audit record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecisionBy {
    /// A statically compiled-out capability gate.
    Capability,
    /// Policy rules (allow ceiling or deny override).
    Rules,
    /// A runtime revocation overlay.
    Revocation,
    /// A native Rust [`PermissionHook`].
    Rust,
    /// A JavaScript policy authorizer.
    Js,
    /// A policy fault (invalid callback, timeout, disconnected service).
    Fault,
    /// No authorizer voted and the static result was retained.
    Pass,
}

impl DecisionBy {
    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Capability => "capability",
            Self::Rules => "rules",
            Self::Revocation => "revocation",
            Self::Rust => "rust",
            Self::Js => "js",
            Self::Fault => "fault",
            Self::Pass => "pass",
        }
    }
}

/// Filesystem namespace for an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Namespace {
    /// Native host filesystem path.
    Host,
    /// Virtual filesystem path.
    Virtual,
    /// Canonical npm virtual package file ID.
    Npm,
}

impl Namespace {
    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Virtual => "virtual",
            Self::Npm => "npm",
        }
    }
}

/// Role of a filesystem path in a composite operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileRole {
    /// A single-file operand.
    Single,
    /// A read source.
    Source,
    /// A write destination.
    Destination,
    /// A private staging location.
    Staging,
    /// The launcher-selected entry file.
    Entry,
}

/// Environment store backing an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EnvStore {
    /// Process environment store.
    Process,
    /// Guest overlay store.
    Overlay,
    /// Worker environment store.
    Worker,
    /// Virtual/in-memory environment store.
    Virtual,
}

/// Why an environment variable is being accessed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EnvPurpose {
    /// Direct getter/descriptor access.
    Direct,
    /// Enumeration of variable names.
    Enumerate,
    /// Variable expansion or substitution.
    Expand,
    /// Inherited environment for a child.
    Inherit,
    /// Configuration provider lookup.
    Provider,
}

/// Network transport family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transport {
    /// TCP stream.
    Tcp,
    /// TLS stream.
    Tls,
    /// UDP datagrams.
    Udp,
    /// QUIC connection.
    Quic,
    /// Unix-domain socket.
    Unix,
    /// Local named pipe.
    Pipe,
    /// DNS question.
    Dns,
}

/// Worker entry kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// Local file.
    File,
    /// `file:` URL.
    FileUrl,
    /// `data:` URL.
    Data,
    /// Inline eval string.
    Eval,
    /// Remote URL.
    Remote,
    /// npm package entry.
    Npm,
}

impl EntryKind {
    /// All worker entry kinds in canonical order.
    pub const ALL: [Self; 6] = [
        Self::File,
        Self::FileUrl,
        Self::Data,
        Self::Eval,
        Self::Remote,
        Self::Npm,
    ];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::FileUrl => "file-url",
            Self::Data => "data",
            Self::Eval => "eval",
            Self::Remote => "remote",
            Self::Npm => "npm",
        }
    }

    /// Parses an exact entry kind name.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] for unknown spellings.
    pub fn parse(raw: &str) -> Result<Self, PermissionError> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == raw)
            .ok_or(PermissionError::InvalidTarget)
    }
}

/// FFI image identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Image {
    /// A verified library at a concrete absolute path.
    Library,
    /// The current process image.
    SelfImage,
    /// An unscoped raw pointer/memory/callback capability.
    Raw,
}

/// Synchronous or asynchronous operation classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Synchronous operation.
    Sync,
    /// Asynchronous operation.
    Async,
}

impl Mode {
    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Async => "async",
        }
    }
}

/// Stage of an operation when an authorization check occurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Before validation/resolution.
    Request,
    /// After resolution to concrete identities.
    Resolved,
    /// At actual effect/use boundary.
    Use,
}

impl Phase {
    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Resolved => "resolved",
            Self::Use => "use",
        }
    }
}

/// Closed initial vocabulary for `sys:resource:<name>` selectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SysResource {
    /// Current working directory.
    Cwd,
    /// Process/user identity.
    Identity,
    /// Host name.
    Hostname,
    /// OS release/build metadata.
    Release,
    /// Standard directories.
    Dirs,
    /// CPU information.
    Cpu,
    /// Memory information.
    Memory,
    /// Network interfaces.
    Interfaces,
    /// Process metadata.
    Process,
    /// Process arguments.
    ProcessArgs,
    /// Executable path.
    ExecPath,
    /// Resource limits.
    Limits,
    /// File creation mask.
    Umask,
    /// Terminal/TTY metadata.
    Tty,
    /// Signal registration/control.
    Signals,
    /// Current user.
    User,
    /// System accounts.
    Accounts,
    /// Mount table.
    Mounts,
    /// Jail/container metadata.
    Jails,
    /// Service manager state/actions.
    Service,
    /// Scheduler state/actions.
    Scheduler,
    /// Windows registry.
    Registry,
    /// Keyring/credential store.
    Keyring,
    /// SSH agent.
    Agent,
    /// Heap introspection.
    Heap,
    /// Telemetry provider/export.
    Telemetry,
    /// Single executable application assets.
    Sea,
    /// Shared environment store control.
    SharedEnv,
    /// Standard input/output/error streams.
    Stdio,
    /// VM context.
    Context,
    /// VM/JS evaluation.
    Eval,
}

impl SysResource {
    /// All registered resources in canonical order.
    pub const ALL: [Self; 31] = [
        Self::Cwd,
        Self::Identity,
        Self::Hostname,
        Self::Release,
        Self::Dirs,
        Self::Cpu,
        Self::Memory,
        Self::Interfaces,
        Self::Process,
        Self::ProcessArgs,
        Self::ExecPath,
        Self::Limits,
        Self::Umask,
        Self::Tty,
        Self::Signals,
        Self::User,
        Self::Accounts,
        Self::Mounts,
        Self::Jails,
        Self::Service,
        Self::Scheduler,
        Self::Registry,
        Self::Keyring,
        Self::Agent,
        Self::Heap,
        Self::Telemetry,
        Self::Sea,
        Self::SharedEnv,
        Self::Stdio,
        Self::Context,
        Self::Eval,
    ];

    /// Returns the lowercase wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cwd => "cwd",
            Self::Identity => "identity",
            Self::Hostname => "hostname",
            Self::Release => "release",
            Self::Dirs => "dirs",
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Interfaces => "interfaces",
            Self::Process => "process",
            Self::ProcessArgs => "process-args",
            Self::ExecPath => "exec-path",
            Self::Limits => "limits",
            Self::Umask => "umask",
            Self::Tty => "tty",
            Self::Signals => "signals",
            Self::User => "user",
            Self::Accounts => "accounts",
            Self::Mounts => "mounts",
            Self::Jails => "jails",
            Self::Service => "service",
            Self::Scheduler => "scheduler",
            Self::Registry => "registry",
            Self::Keyring => "keyring",
            Self::Agent => "agent",
            Self::Heap => "heap",
            Self::Telemetry => "telemetry",
            Self::Sea => "sea",
            Self::SharedEnv => "shared-env",
            Self::Stdio => "stdio",
            Self::Context => "context",
            Self::Eval => "eval",
        }
    }

    /// Parses an exact registered resource name.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidTarget`] when the resource is outside
    /// the closed vocabulary.
    pub fn parse(raw: &str) -> Result<Self, PermissionError> {
        Self::ALL
            .into_iter()
            .find(|resource| resource.as_str() == raw)
            .ok_or(PermissionError::InvalidTarget)
    }
}

/// Detailed engine-neutral operand metadata for a permission event.
#[derive(Clone, PartialEq, Eq)]
pub enum PermissionDetail {
    /// Filesystem effect.
    Fs {
        /// Concrete filesystem verb.
        verb: FsVerb,
        /// Target namespace.
        namespace: Namespace,
        /// Absolute normalized host path, VFS path, or npm ID.
        path: String,
        /// Role in the operation.
        role: FileRole,
        /// Requested symlink-following semantics.
        follow: bool,
        /// Whether the target came from a retained handle.
        via_handle: bool,
    },
    /// Environment effect.
    Env {
        /// Concrete environment verb.
        verb: EnvVerb,
        /// Normalized variable name.
        key: String,
        /// Backing environment store.
        store: EnvStore,
        /// Why the variable is accessed.
        purpose: EnvPurpose,
    },
    /// Network effect.
    Net {
        /// Concrete network verb.
        verb: NetVerb,
        /// Transport family.
        transport: Transport,
        /// Logical DNS name or host as supplied by the adapter.
        host: Option<String>,
        /// Logical endpoint port, local for listen/accept.
        port: Option<u16>,
        /// Pinned or literal IP address.
        ip: Option<IpAddr>,
        /// Remote peer port on accept.
        peer_port: Option<u16>,
        /// Absolute IPC socket path or canonical pipe.
        ipc_path: Option<String>,
        /// Lowercase URL scheme without colon.
        scheme: Option<String>,
        /// Uppercase HTTP method when known.
        method: Option<String>,
        /// Uppercase DNS record type when known.
        rrtype: Option<String>,
        /// Redirect hop count.
        hop: u32,
        /// Retry attempt count.
        attempt: u32,
    },
    /// Process/worker effect.
    Run {
        /// Concrete run verb.
        verb: RunVerb,
        /// Resolved absolute executable path.
        executable: Option<String>,
        /// Argument count.
        argc: u32,
        /// Working directory.
        cwd: Option<String>,
        /// Explicit shell mode flag.
        shell: bool,
        /// Whether child inherits environment.
        inherited_env: bool,
        /// Target process identifier for kill.
        pid: Option<u32>,
        /// Signal name for kill.
        signal: Option<String>,
        /// Worker entry kind.
        entry: Option<EntryKind>,
    },
    /// FFI effect.
    Ffi {
        /// Concrete FFI verb.
        verb: FfiVerb,
        /// Image identity.
        image: Image,
        /// Absolute library path when `image == Image::Library`.
        path: Option<String>,
        /// Symbol name when applicable.
        symbol: Option<String>,
    },
    /// Native addon effect.
    Native {
        /// Concrete native verb.
        verb: NativeVerb,
        /// Local `.node` addon path.
        path: String,
    },
    /// System resource/stream/VM/host effect.
    Sys {
        /// Concrete system verb.
        verb: SysVerb,
        /// Registered resource name.
        resource: String,
        /// Host-defined action label.
        action: String,
        /// Registered host module specifier for `sys:host`.
        module: Option<String>,
        /// Host export name for `sys:host`.
        export_name: Option<String>,
    },
}

impl PermissionDetail {
    /// Returns the concrete verb of this detail.
    #[must_use]
    pub const fn verb(&self) -> Verb {
        match self {
            Self::Fs { verb, .. } => Verb::Fs(*verb),
            Self::Env { verb, .. } => Verb::Env(*verb),
            Self::Net { verb, .. } => Verb::Net(*verb),
            Self::Run { verb, .. } => Verb::Run(*verb),
            Self::Ffi { verb, .. } => Verb::Ffi(*verb),
            Self::Native { verb, .. } => Verb::Native(*verb),
            Self::Sys { verb, .. } => Verb::Sys(*verb),
        }
    }

    /// Returns the domain of this detail.
    #[must_use]
    pub const fn domain(&self) -> PermissionDomain {
        self.verb().domain()
    }
}

impl fmt::Debug for PermissionDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Sensitive operands (paths, env keys, executables, symbols, module
        // names) are intentionally redacted from diagnostics.
        match self {
            Self::Fs {
                verb, namespace, ..
            } => f
                .debug_struct("Fs")
                .field("verb", verb)
                .field("namespace", namespace)
                .finish_non_exhaustive(),
            Self::Env {
                verb,
                store,
                purpose,
                ..
            } => f
                .debug_struct("Env")
                .field("verb", verb)
                .field("store", store)
                .field("purpose", purpose)
                .finish_non_exhaustive(),
            Self::Net {
                verb,
                transport,
                port,
                ..
            } => f
                .debug_struct("Net")
                .field("verb", verb)
                .field("transport", transport)
                .field("port", port)
                .finish_non_exhaustive(),
            Self::Run { verb, argc, .. } => f
                .debug_struct("Run")
                .field("verb", verb)
                .field("argc", argc)
                .finish_non_exhaustive(),
            Self::Ffi { verb, image, .. } => f
                .debug_struct("Ffi")
                .field("verb", verb)
                .field("image", image)
                .finish_non_exhaustive(),
            Self::Native { verb, .. } => f
                .debug_struct("Native")
                .field("verb", verb)
                .finish_non_exhaustive(),
            Self::Sys { verb, action, .. } => f
                .debug_struct("Sys")
                .field("verb", verb)
                .field("action", action)
                .finish_non_exhaustive(),
        }
    }
}

/// One engine-neutral permission check event.
#[derive(Clone, PartialEq, Eq)]
pub struct PermissionEvent {
    /// Per-tree unique opaque operation identifier.
    pub id: u64,
    /// Zero-based step number within a multi-step operation.
    pub step: u32,
    /// Runtime/child identifier.
    pub runtime_id: u64,
    /// Canonical adapter origin, for example `vael:fs` or `loader`.
    pub origin: String,
    /// Host-defined operation label.
    pub operation: String,
    /// Synchronous or asynchronous classification.
    pub mode: Mode,
    /// Request/resolved/use phase.
    pub phase: Phase,
    /// Detailed typed operand metadata.
    pub detail: PermissionDetail,
}

impl PermissionEvent {
    /// Returns the concrete verb of this event.
    #[must_use]
    pub const fn verb(&self) -> Verb {
        self.detail.verb()
    }
}

impl fmt::Debug for PermissionEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PermissionEvent")
            .field("id", &self.id)
            .field("step", &self.step)
            .field("runtime_id", &self.runtime_id)
            .field("origin", &self.origin)
            .field("operation", &self.operation)
            .field("mode", &self.mode)
            .field("phase", &self.phase)
            .field("detail", &self.detail)
            .finish()
    }
}

/// One final audit record for a decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionAudit {
    /// The event that was decided.
    pub event: PermissionEvent,
    /// Whether the effect was allowed.
    pub allowed: bool,
    /// Which stage decided.
    pub by: DecisionBy,
}

/// A concrete request descriptor for policy/engine evaluation.
///
/// `target` uses the selector grammar and is therefore kind-tagged, for example
/// `key:APP_MODE`, `path:/work/in/file.txt`, or `host:api.example.org:443`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRequest {
    /// Requested domain.
    pub domain: PermissionDomain,
    /// One concrete verb belonging to `domain`.
    pub verb: Verb,
    /// Concrete selector target string.
    pub target: String,
}

impl PermissionRequest {
    /// Creates a request after checking that the verb belongs to the domain.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidVerb`] on domain/verb mismatch.
    pub fn new(
        domain: PermissionDomain,
        verb: Verb,
        target: impl Into<String>,
    ) -> Result<Self, PermissionError> {
        if verb.domain() != domain {
            return Err(PermissionError::InvalidVerb);
        }
        Ok(Self {
            domain,
            verb,
            target: target.into(),
        })
    }
}

/// A query/revocation descriptor with optional verb and target scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionDescriptor {
    /// Requested domain.
    pub domain: PermissionDomain,
    /// One concrete verb, or `None` for all domain verbs.
    pub verb: Option<Verb>,
    /// Optional kind-tagged selector target, or `None` for the whole scope.
    pub target: Option<String>,
}

impl PermissionDescriptor {
    /// Creates a descriptor selecting one domain.
    #[must_use]
    pub fn domain(domain: PermissionDomain) -> Self {
        Self {
            domain,
            verb: None,
            target: None,
        }
    }

    /// Sets a concrete verb.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionError::InvalidVerb`] if the verb belongs to another
    /// domain.
    pub fn with_verb(mut self, verb: Verb) -> Result<Self, PermissionError> {
        if verb.domain() != self.domain {
            return Err(PermissionError::InvalidVerb);
        }
        self.verb = Some(verb);
        Ok(self)
    }

    /// Sets a kind-tagged selector target.
    #[must_use]
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }
}

/// A synchronous, trusted Rust authorizer.
pub trait PermissionHook: Send + Sync + 'static {
    /// Casts one vote for an event. Every matching hook must allow.
    fn decide(&self, event: &PermissionEvent) -> PermissionDecision;
}

impl<F> PermissionHook for F
where
    F: Fn(&PermissionEvent) -> PermissionDecision + Send + Sync + 'static,
{
    fn decide(&self, event: &PermissionEvent) -> PermissionDecision {
        self(event)
    }
}

/// A best-effort observer of final decisions.
pub trait PermissionObserver: Send + Sync + 'static {
    /// Receives one final audit record.
    fn observe(&self, record: &PermissionAudit);
}

impl<F> PermissionObserver for F
where
    F: Fn(&PermissionAudit) + Send + Sync + 'static,
{
    fn observe(&self, record: &PermissionAudit) {
        self(record);
    }
}
