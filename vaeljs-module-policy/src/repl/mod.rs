//! Engine-neutral interactive REPL policy.
//!
//! This module contains the syntax completeness probe, the AST-aware turn
//! planner and rewriter, and the public types shared by the two engine adapters.
//! It has no JavaScript engine dependency and performs no I/O.
//!
//! The unit of persistence is a lexical cell: each accepted turn is compiled
//! into a unique in-memory ES module exporting one async factory. Existing
//! bindings are read and written through a private environment table supplied
//! by the host, while new declarations remain native lexical declarations and
//! are published as accessor descriptors only after the turn succeeds.

#![allow(
    clippy::result_large_err,
    reason = "the structured diagnostic port returns diagnostics by value"
)]

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use url::Url;

pub mod bindings;
pub mod completion;
pub mod imports;
pub mod plan;
pub mod probe;

pub use completion::{
    CompletionKind, CompletionQuery, CompletionRange, parse_completion_context,
    validate_completion_result,
};

/// Maximum UTF-8 bytes of source accepted for one turn.
pub const REPL_MAX_SOURCE_BYTES: usize = 256 * 1024;
/// Maximum physical lines accepted for one turn.
pub const REPL_MAX_SOURCE_LINES: usize = 4096;
/// Maximum cumulative pending-turn source bytes reparsed before requiring a
/// different input mode.
pub const REPL_MAX_CUMULATIVE_PROBE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum AST visits during a planner walk.
pub const REPL_MAX_AST_VISITS: usize = 50_000;
/// Maximum structural nesting depth for TypeScript input.
pub const REPL_MAX_TS_DEPTH: usize = 256;
/// Maximum structural nesting depth for JavaScript input.
pub const REPL_MAX_JS_DEPTH: usize = 128;
/// Maximum declarations collected from one turn.
pub const REPL_MAX_DECLARATIONS: usize = 1024;
/// Maximum generated source bytes for one turn.
pub const REPL_MAX_GENERATED_BYTES: usize = 1024 * 1024;
/// Maximum attempted engine modules in one generation.
pub const REPL_MAX_GENERATION_MODULES: u64 = 4096;
/// Maximum generated source bytes in one generation.
pub const REPL_MAX_GENERATION_GENERATED_BYTES: usize = 16 * 1024 * 1024;
/// Maximum published binding names in one generation.
pub const REPL_MAX_PUBLISHED_NAMES: usize = 8192;

/// Stable diagnostic source code for a syntax/parse error.
pub const REPL_SYNTAX: &str = "REPL_SYNTAX";
/// Stable diagnostic source code for a continuation that was forced to end.
pub const REPL_INCOMPLETE: &str = "REPL_INCOMPLETE";
/// Stable diagnostic source code for a duplicate binding declaration.
pub const REPL_DUPLICATE_BINDING: &str = "REPL_DUPLICATE_BINDING";
/// Stable diagnostic source code for unsupported shell syntax.
pub const REPL_UNSUPPORTED: &str = "REPL_UNSUPPORTED";
/// Stable diagnostic source code for an exceeded session or input limit.
pub const REPL_SESSION_LIMIT: &str = "REPL_SESSION_LIMIT";
/// Stable diagnostic source code for a stale, foreign, or reused plan.
pub const REPL_STALE_PLAN: &str = "REPL_STALE_PLAN";
/// Stable diagnostic source code for a caught JavaScript exception.
pub const REPL_ERROR: &str = "REPL_ERROR";

/// How the next physical line should be joined to a buffered continuation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinMode {
    /// Insert one LF before the next line.
    WithNewline,
    /// Append the next line directly (inside an unterminated string literal).
    WithoutNewline,
}

/// Information for a buffer that can continue on the next line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Continuation {
    /// Line join mode for the next physical line.
    pub join: JoinMode,
    /// Optional 1-based location of the unmatched opener.
    pub open_line: Option<u32>,
    /// Optional 1-based column of the unmatched opener.
    pub open_column: Option<u32>,
}

/// Syntax mode selected for a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyntaxMode {
    /// Erasable TypeScript (`.ts`, `.mts`, `.vts`, or extensionless shell input).
    TypeScript,
    /// ECMAScript (`.js`, `.mjs`, `.vjs` loaded files).
    JavaScript,
}

/// Where a turn came from and which base relative imports use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// Absolute native path used as the diagnostic origin.
    pub display_path: PathBuf,
    /// Syntax grammar and erasure mode.
    pub syntax: SyntaxMode,
    /// Absolute directory used as the synthetic module base.
    pub base_dir: PathBuf,
}

impl Origin {
    /// Creates an origin for `display_path` with explicit syntax mode and base.
    pub fn new(
        display_path: impl Into<PathBuf>,
        syntax: SyntaxMode,
        base_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            display_path: display_path.into(),
            syntax,
            base_dir: base_dir.into(),
        }
    }

    /// Returns the file URL used to name diagnostics for this origin.
    #[must_use]
    pub fn file_url(&self) -> Url {
        Url::from_file_path(&self.display_path).unwrap_or_else(|_| {
            let name = self
                .display_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("turn.ts");
            Url::parse(&format!("file:///repl/{name}")).expect("static fallback URL is valid")
        })
    }
}

/// A structured, sanitized shell diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// Human-readable message.
    pub message: String,
    /// Optional origin display path.
    pub origin: Option<String>,
    /// Optional 1-based line number.
    pub line: Option<u32>,
    /// Optional 1-based column number.
    pub column: Option<u32>,
    /// Optional bounded source excerpt.
    pub excerpt: Option<String>,
    /// Optional sanitized cause.
    pub cause: Option<String>,
}

impl Diagnostic {
    /// Creates a diagnostic with a code and message.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            origin: None,
            line: None,
            column: None,
            excerpt: None,
            cause: None,
        }
    }

    /// Adds an origin path.
    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }

    /// Adds a 1-based line and column.
    pub fn with_position(mut self, line: u32, column: u32) -> Self {
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    /// Adds a bounded excerpt.
    pub fn with_excerpt(mut self, excerpt: impl Into<String>) -> Self {
        self.excerpt = Some(excerpt.into());
        self
    }

    /// Adds a sanitized cause.
    pub fn with_cause(mut self, cause: impl Into<String>) -> Self {
        self.cause = Some(cause.into());
        self
    }
}

/// Result of probing one source buffer.
#[derive(Clone, Debug)]
pub enum Probe {
    /// Blank or comment-only input: emit nothing and do not change slots.
    Empty,
    /// The buffer can continue on another line.
    More(Continuation),
    /// Genuine syntax or policy error: do not continue.
    Invalid(Diagnostic),
    /// Complete accepted turn ready to execute.
    Ready(PreparedTurn),
}

/// One declared or imported binding published by a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingInfo {
    /// The declared/imported local name.
    pub name: String,
    /// Whether the cell is mutable after publication.
    pub mutable: bool,
}

/// Options controlling one evaluated turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnOptions {
    /// True for interactive terminal sessions.
    pub interactive: bool,
    /// Terminal columns used for pretty wrapping.
    pub columns: usize,
}

impl Default for TurnOptions {
    fn default() -> Self {
        Self {
            interactive: true,
            columns: 80,
        }
    }
}

/// Semantic style role for a rendered result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleRole {
    /// Default unstyled text.
    Plain,
    /// Strings and prompts (green, SGR 32).
    Green,
    /// Numbers, booleans, and warnings (amber, SGR 33).
    Yellow,
    /// Errors and command names (magenta, SGR 35).
    Magenta,
    /// Undefined, continuation, and hints (gray, SGR 90).
    Gray,
}

/// One term's disposition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnDisposition {
    /// A successfully committed value with its plain text and style role.
    Value(String, StyleRole),
    /// A caught JavaScript exception/rejection.
    Thrown(Diagnostic),
    /// A rejected plan or invalid input.
    Invalid(Diagnostic),
    /// The guest requested process exit.
    Exited(i32),
    /// The turn was interrupted by the user.
    Interrupted,
    /// The engine/realm must be recreated before further turns.
    ResetRequired(Diagnostic),
}

/// Outcome of one evaluated turn plus detached diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnOutcome {
    /// Primary disposition.
    pub disposition: TurnDisposition,
    /// Detached host diagnostics not attributed to the turn exception.
    pub diagnostics: Vec<Diagnostic>,
}

impl TurnOutcome {
    /// Builds an outcome from a disposition.
    pub fn new(disposition: TurnDisposition) -> Self {
        Self {
            disposition,
            diagnostics: Vec::new(),
        }
    }

    /// Appends a detached diagnostic.
    pub fn with_diagnostic(mut self, diagnostic: Diagnostic) -> Self {
        self.diagnostics.push(diagnostic);
        self
    }
}

/// One inert allowlisted style open/close pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StylePair {
    /// Opening SGR sequence.
    pub open: String,
    /// Closing SGR sequence.
    pub close: String,
}

/// Allowlisted, zero-cyan styling palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Green strings/prompt (SGR 32/39).
    pub green: StylePair,
    /// Yellow numbers/booleans/warnings (SGR 33/39).
    pub yellow: StylePair,
    /// Magenta errors/commands (SGR 35/39).
    pub magenta: StylePair,
    /// Gray undefined/hints (SGR 90/39).
    pub gray: StylePair,
}

impl Palette {
    /// Returns the fixed allowlisted zero-cyan palette.
    #[must_use]
    pub fn allowlisted() -> Self {
        let pair = |open: &str| StylePair {
            open: open.to_string(),
            close: "\x1b[39m".to_string(),
        };
        Self {
            green: pair("\x1b[32m"),
            yellow: pair("\x1b[33m"),
            magenta: pair("\x1b[35m"),
            gray: pair("\x1b[90m"),
        }
    }

    /// Returns whether every open/close sequence is one of the allowlisted
    /// zero-cyan SGR pairs.
    #[must_use]
    pub fn is_allowlisted(&self) -> bool {
        let allowed = [
            ("\x1b[32m", "\x1b[39m"),
            ("\x1b[33m", "\x1b[39m"),
            ("\x1b[35m", "\x1b[39m"),
            ("\x1b[90m", "\x1b[39m"),
        ];
        [&self.green, &self.yellow, &self.magenta, &self.gray]
            .into_iter()
            .all(|pair| {
                allowed
                    .iter()
                    .any(|(open, close)| pair.open == *open && pair.close == *close)
            })
    }
}

/// Immutable boot metadata exposed by a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionMetadata {
    /// Current realm generation.
    pub generation: u64,
    /// Sorted canonical enabled module specifiers (`vael:` and `node:`).
    pub modules: Vec<String>,
    /// Zero-cyan allowlisted palette.
    pub palette: Palette,
}

impl SessionMetadata {
    /// Creates metadata for a generation, module snapshot, and palette.
    pub fn new(generation: u64, mut modules: Vec<String>, palette: Palette) -> Self {
        modules.sort();
        modules.dedup();
        Self {
            generation,
            modules,
            palette,
        }
    }
}

/// A sendable, idempotent cancellation capability for a running turn.
#[derive(Clone)]
pub struct InterruptHandle {
    callback: Arc<dyn Fn() + Send + Sync>,
}

impl InterruptHandle {
    /// Creates an interrupt handle from an engine callback.
    pub fn new(callback: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            callback: Arc::new(callback),
        }
    }

    /// Requests cancellation. Repeated calls coalesce in the engine callback.
    pub fn interrupt(&self) {
        (self.callback)();
    }
}

impl std::fmt::Debug for InterruptHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InterruptHandle(..)")
    }
}

/// Engine-neutral synchronous session port.
pub trait Session {
    /// Engine/infrastructure error type. Thrown JavaScript values are never `Err`.
    type Error;

    /// Probes source for completeness and, when complete, produces a plan.
    fn prepare(&self, source: &str, origin: Origin) -> Probe;

    /// Executes one previously prepared turn.
    fn evaluate(
        &mut self,
        prepared: PreparedTurn,
        options: TurnOptions,
    ) -> Result<TurnOutcome, Self::Error>;

    /// Returns getter-free completion candidates for a lexical query.
    fn complete(&self, query: &CompletionQuery) -> Result<Vec<String>, Self::Error>;

    /// Returns immutable session metadata.
    fn metadata(&self) -> &SessionMetadata;

    /// Returns an interrupt handle for the active turn.
    fn interrupt_handle(&self) -> InterruptHandle;

    /// Returns an explicit process exit code when the guest set one.
    fn exit_code(&self) -> Option<i32>;
}

/// An opaque, single-use planned turn.
#[derive(Clone, Debug)]
pub struct PreparedTurn {
    pub(crate) planner_token: u64,
    pub(crate) turn: u64,
    pub(crate) generation: u64,
    pub(crate) binding_revision: u64,
    pub(crate) origin: Origin,
    pub(crate) original_source: String,
    pub(crate) stripped_source: String,
    pub(crate) generated_source: String,
    pub(crate) module_path: PathBuf,
    pub(crate) module_url: Url,
    pub(crate) new_bindings: Vec<BindingInfo>,
}

impl PreparedTurn {
    /// Returns the generated ES module source.
    #[must_use]
    pub fn generated_source(&self) -> &str {
        &self.generated_source
    }

    /// Returns the synthetic module URL.
    #[must_use]
    pub fn module_url(&self) -> &Url {
        &self.module_url
    }

    /// Returns the absolute synthetic module path that must not already exist.
    #[must_use]
    pub fn module_path(&self) -> &Path {
        &self.module_path
    }

    /// Returns the diagnostic origin.
    #[must_use]
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// Returns the normalized original source for diagnostics/history.
    #[must_use]
    pub fn original_source(&self) -> &str {
        &self.original_source
    }

    /// Returns the stripped ECMAScript source.
    #[must_use]
    pub fn stripped_source(&self) -> &str {
        &self.stripped_source
    }

    /// Returns the bindings this turn publishes on success.
    #[must_use]
    pub fn new_bindings(&self) -> &[BindingInfo] {
        &self.new_bindings
    }

    /// Returns the stamped turn number.
    #[must_use]
    pub fn turn_number(&self) -> u64 {
        self.turn
    }

    /// Returns the generation stamp.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns the binding revision stamp.
    #[must_use]
    pub fn binding_revision(&self) -> u64 {
        self.binding_revision
    }
}

/// Shared planner state owned by each engine adapter.
static NEXT_PLANNER_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_planner_token() -> u64 {
    NEXT_PLANNER_TOKEN.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub struct TurnPlanner {
    token: u64,
    generation: u64,
    next_turn: u64,
    binding_revision: u64,
    bindings: BTreeMap<String, BindingInfo>,
    used_turns: HashSet<u64>,
    probe_bytes: Cell<usize>,
    attempted_modules: u64,
    generated_bytes: usize,
}

impl TurnPlanner {
    /// Creates a planner for a new realm generation.
    pub fn new(generation: u64) -> Self {
        Self {
            token: next_planner_token(),
            generation,
            next_turn: 0,
            binding_revision: 0,
            bindings: BTreeMap::new(),
            used_turns: HashSet::new(),
            probe_bytes: Cell::new(0),
            attempted_modules: 0,
            generated_bytes: 0,
        }
    }

    /// Returns the current generation number.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns the current binding revision.
    #[must_use]
    pub fn binding_revision(&self) -> u64 {
        self.binding_revision
    }

    /// Returns committed binding information in name order.
    #[must_use]
    pub fn bindings(&self) -> Vec<BindingInfo> {
        self.bindings.values().cloned().collect()
    }

    /// Returns whether a name is already reserved in this generation.
    #[must_use]
    pub fn has_binding(&self, name: &str) -> bool {
        self.bindings.contains_key(name)
    }

    /// Clears the cumulative probe counter, e.g. after `.break`/Ctrl+C.
    pub fn reset_probe_budget(&self) {
        self.probe_bytes.set(0);
    }

    /// Probes `source` and, when complete, plans a single-use turn.
    pub fn prepare(&mut self, source: &str, origin: Origin) -> Probe {
        let charged = match self.probe_bytes.get().checked_add(source.len()) {
            Some(total) if total <= REPL_MAX_CUMULATIVE_PROBE_BYTES => total,
            _ => {
                return Probe::Invalid(
                    Diagnostic::new(
                        REPL_SESSION_LIMIT,
                        "cumulative multiline input exceeds 32 MiB; use .editor or .load",
                    )
                    .with_origin(origin.display_path.display().to_string()),
                );
            }
        };
        self.probe_bytes.set(charged);
        let analysis = probe::analyze(source, &origin);
        match analysis {
            probe::Analysis::Empty => {
                self.probe_bytes.set(0);
                Probe::Empty
            }
            probe::Analysis::More(cont) => Probe::More(cont),
            probe::Analysis::Invalid(diag) => {
                self.probe_bytes.set(0);
                Probe::Invalid(diag)
            }
            probe::Analysis::Complete(complete) => {
                self.probe_bytes.set(0);
                let turn_number = self.next_turn;
                let module_path =
                    synthetic_module_path(&origin.base_dir, self.generation, turn_number);
                let module_url = Url::from_file_path(&module_path).unwrap_or_else(|_| {
                    Url::parse(&format!(
                        "file:///repl/repl-{}-{}.mjs",
                        self.generation, turn_number
                    ))
                    .expect("static fallback module URL is valid")
                });
                let planned = plan::plan_turn(
                    &origin,
                    complete,
                    module_path,
                    module_url,
                    turn_number,
                    self.generation,
                    self.binding_revision,
                    &self.bindings,
                );
                match planned {
                    Ok(turn) => {
                        let generated_len = turn.generated_source.len();
                        if turn.new_bindings.len() > REPL_MAX_DECLARATIONS {
                            return Probe::Invalid(
                                Diagnostic::new(
                                    REPL_SESSION_LIMIT,
                                    "too many declarations in one turn",
                                )
                                .with_origin(origin.display_path.display().to_string()),
                            );
                        }
                        if self.attempted_modules >= REPL_MAX_GENERATION_MODULES
                            || self.generated_bytes.saturating_add(generated_len)
                                > REPL_MAX_GENERATION_GENERATED_BYTES
                            || self.bindings.len() + turn.new_bindings.len()
                                > REPL_MAX_PUBLISHED_NAMES
                        {
                            return Probe::Invalid(
                                Diagnostic::new(
                                    REPL_SESSION_LIMIT,
                                    "session limit reached; use .clear",
                                )
                                .with_origin(origin.display_path.display().to_string()),
                            );
                        }
                        // Allocate and stamp the turn only after every check passes.
                        let mut turn = turn;
                        turn.planner_token = self.token;
                        turn.turn = turn_number;
                        self.next_turn += 1;
                        self.attempted_modules += 1;
                        self.generated_bytes = self.generated_bytes.saturating_add(generated_len);
                        Probe::Ready(turn)
                    }
                    Err(diag) => {
                        self.probe_bytes.set(0);
                        Probe::Invalid(diag)
                    }
                }
            }
        }
    }

    /// Accepts a plan exactly once, rejecting stale, foreign, or reused plans.
    pub fn accept(&mut self, plan: &PreparedTurn) -> Result<(), Diagnostic> {
        if plan.planner_token != self.token
            || plan.generation != self.generation
            || plan.binding_revision != self.binding_revision
            || plan.turn + 1 != self.next_turn
            || self.used_turns.contains(&plan.turn)
        {
            return Err(Diagnostic::new(
                REPL_STALE_PLAN,
                "planned turn is stale, foreign, or already used",
            )
            .with_origin(plan.origin.display_path.display().to_string()));
        }
        self.used_turns.insert(plan.turn);
        Ok(())
    }

    /// Publishes the turn's bindings after a successful checkpoint.
    pub fn commit_bindings(&mut self, names: &[BindingInfo]) -> Result<(), Diagnostic> {
        let mut seen = HashSet::new();
        for binding in names {
            if !seen.insert(binding.name.clone()) || self.bindings.contains_key(&binding.name) {
                return Err(Diagnostic::new(
                    REPL_DUPLICATE_BINDING,
                    format!(
                        "`{}` is already declared in this session; assign it instead or use .clear",
                        binding.name
                    ),
                ));
            }
        }
        for binding in names {
            self.bindings.insert(binding.name.clone(), binding.clone());
            if binding.name == "_" || binding.name == "_error" {
                // Explicit declarations replace the automatic slot and remain
                // reserved for the rest of the generation.
            }
        }
        self.binding_revision = self.binding_revision.saturating_add(1);
        Ok(())
    }
}

fn synthetic_module_path(base_dir: &Path, generation: u64, turn: u64) -> PathBuf {
    let pid = std::process::id();
    base_dir.join(format!("[repl-{pid}-{generation}-{turn}].mjs"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_is_allowlisted_and_zero_cyan() {
        let palette = Palette::allowlisted();
        assert!(palette.is_allowlisted());
        for pair in [
            &palette.green,
            &palette.yellow,
            &palette.magenta,
            &palette.gray,
        ] {
            assert!(!pair.open.contains("[36m"));
            assert!(!pair.open.contains("[96m"));
            assert!(!pair.open.contains("[46m"));
            assert!(!pair.open.contains("[106m"));
        }
        let mut bad = Palette::allowlisted();
        bad.green.open = "\x1b[36m".to_string();
        assert!(!bad.is_allowlisted());
    }

    #[test]
    fn planner_rejects_stale_and_reused_plans() {
        let mut planner = TurnPlanner::new(1);
        let origin = Origin::new("/tmp/[repl-1-0].vts", SyntaxMode::TypeScript, "/tmp");
        let Probe::Ready(plan) = planner.prepare("1 + 2", origin.clone()) else {
            panic!("expected ready plan");
        };
        planner.accept(&plan).expect("first accept");
        assert_eq!(planner.accept(&plan).unwrap_err().code, REPL_STALE_PLAN);
        let Probe::Ready(second) = planner.prepare("3", origin) else {
            panic!("expected second ready plan");
        };
        assert_eq!(planner.accept(&plan).unwrap_err().code, REPL_STALE_PLAN);
        planner.accept(&second).expect("second accept");
    }

    #[test]
    fn large_valid_source_plans_with_independent_scratch_budget() {
        let mut planner = TurnPlanner::new(1);
        let origin = Origin::new("/tmp/[repl-1-0].vjs", SyntaxMode::JavaScript, "/tmp");
        let Probe::Ready(first) = planner.prepare("const x = 1;", origin.clone()) else {
            panic!("expected first plan");
        };
        planner.accept(&first).expect("accept first");
        planner
            .commit_bindings(first.new_bindings())
            .expect("commit first binding");

        let mut source = String::new();
        let row = "x;".repeat(100);
        for _ in 0..80 {
            source.push_str(&row);
            source.push('\n');
        }
        source.push('"');
        source.push_str(&"a".repeat(178 * 1024));
        source.push_str("\";\n");
        assert!(source.len() > 190 * 1024);
        assert!(source.len() <= REPL_MAX_SOURCE_BYTES);

        let Probe::Ready(plan) = planner.prepare(&source, origin) else {
            panic!("expected large valid source to plan");
        };
        assert!(plan.generated_source().len() <= REPL_MAX_GENERATED_BYTES);
    }

    #[test]
    fn direct_eval_in_return_argument_is_unsupported() {
        let mut planner = TurnPlanner::new(1);
        let origin = Origin::new("/tmp/[repl-1-0].vts", SyntaxMode::TypeScript, "/tmp");
        let Probe::Invalid(diagnostic) =
            planner.prepare("function f() { return eval(\"1\"); }", origin)
        else {
            panic!("expected direct eval in return to be rejected");
        };
        assert_eq!(diagnostic.code, REPL_UNSUPPORTED);
    }
}
