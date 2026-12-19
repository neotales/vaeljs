//! Native interactive REPL shell, line editor, history, and dot-commands.
//!
//! The controller owns the terminal, history file, source transcript, parser
//! mode, interrupt routing, and command loop. Both CLIs supply a fallible
//! session factory closing over their immutable startup settings; the single
//! owner thread calls the synchronous engine session. No JavaScript engine or
//! async runtime is referenced from this crate.
//!
//! The module is available under the `repl` feature on native Unix and Windows
//! targets. Batch mode (`repl` with non-TTY stdin) never reads or writes disk
//! history and prints no prompts. Full TTY mode uses a raw line editor with
//! bracketed paste, history search, Tab completion, and Ctrl+C interruption; a
//! hard interrupt discards the realm and prints `Interrupted; session reset.`.

use std::ffi::OsString;
use std::path::PathBuf;

mod commands;
mod controller;
mod editor;
mod history;
mod keys;
mod render;
mod terminal;

pub use history::{
    HISTORY_MAX_BYTES, HISTORY_MAX_ENTRIES, HISTORY_MAX_RECORD_BYTES, HistoryChoice, HistoryStore,
    resolve_history_path,
};
pub use render::sanitize_terminal_text;

use controller::Controller;

/// Startup options for [`run`].
#[derive(Clone, Debug)]
pub struct RunOptions {
    /// Program basename used for startup and shell diagnostics.
    pub prog_name: String,
    /// Absolute startup working directory captured after validation.
    pub cwd: PathBuf,
    /// Process arguments exposed to guest code as `process.argv` / `Vael.argv`.
    pub argv: Vec<String>,
    /// Disable REPL styling only (`--no-color`), not editing controls.
    pub no_color: bool,
    /// History selection before environment resolution.
    pub history: HistoryChoice,
}

impl RunOptions {
    /// Creates run options with default history and color behavior.
    pub fn new(prog_name: impl Into<String>, cwd: impl Into<PathBuf>, argv: Vec<String>) -> Self {
        Self {
            prog_name: prog_name.into(),
            cwd: cwd.into(),
            argv,
            no_color: false,
            history: HistoryChoice::Default,
        }
    }

    /// Disables history persistence (`--no-history`).
    #[must_use]
    pub fn with_no_history(mut self) -> Self {
        self.history = HistoryChoice::Disabled;
        self
    }

    /// Selects an explicit history file (`--history-file <path>`).
    #[must_use]
    pub fn with_history_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.history = HistoryChoice::Explicit(path.into());
        self
    }

    /// Disables REPL styling (`--no-color`).
    #[must_use]
    pub fn with_no_color(mut self, no_color: bool) -> Self {
        self.no_color = no_color;
        self
    }
}

/// Fatal outcome from [`run`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// Initial validation/boot failed before the first prompt (exit code 2).
    Startup(String),
    /// A fatal IO/engine failure after boot (exit code 1).
    Fatal(String),
}

/// Runs one interactive, cooked, or batch shell session.
///
/// `factory` creates a fresh engine session generation; it is called once at
/// boot and again after `.clear` or a hard interrupt reset. A boot failure is a
/// [`RunError::Startup`], and a creation failure after reset is
/// [`RunError::Fatal`].
pub fn run<S, F, E>(options: RunOptions, mut factory: F) -> Result<i32, RunError>
where
    S: vaeljs_module_policy::repl::Session,
    S::Error: std::fmt::Display,
    F: FnMut() -> Result<S, E>,
    E: std::fmt::Display,
{
    let session = factory().map_err(|error| RunError::Startup(error.to_string()))?;
    let controller = Controller::new(options, session, factory)?;
    controller.run()
}

/// Shell-only flags recognized after `repl`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellFlags {
    /// `--no-history`.
    pub no_history: bool,
    /// `--history-file <path>` or `--history-file=<path>`.
    pub history_file: Option<PathBuf>,
    /// `--no-color`.
    pub no_color: bool,
}

/// Consumes one shell-only flag at `args[index]`.
///
/// Returns `Ok(Some(consumed))` when a flag matched (including a separate
/// `--history-file` value), `Ok(None)` when the argument is not a shell flag,
/// or an error for missing, empty, conflicting, or duplicate values. Callers
/// handle `-h`/`--help` before any environment, config, or terminal work.
pub fn consume_shell_option(
    args: &[OsString],
    index: usize,
    flags: &mut ShellFlags,
) -> Result<Option<usize>, String> {
    let Some(argument) = args.get(index) else {
        return Ok(None);
    };
    let Some(text) = argument.to_str() else {
        return Ok(None);
    };
    match text {
        "--no-history" => {
            if flags.history_file.is_some() {
                return Err(
                    "`--no-history` and `--history-file` cannot be used together".to_string(),
                );
            }
            flags.no_history = true;
            Ok(Some(1))
        }
        "--no-color" => {
            flags.no_color = true;
            Ok(Some(1))
        }
        _ if text.starts_with("--no-history=") => {
            Err("`--no-history` does not take a value".to_string())
        }
        _ if text.starts_with("--no-color=") => {
            Err("`--no-color` does not take a value".to_string())
        }
        "--history-file" => {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "`--history-file` requires a path".to_string())?;
            if value.is_empty() {
                return Err("`--history-file` requires a non-empty path".to_string());
            }
            if value.as_encoded_bytes().first() == Some(&b'-') {
                return Err("`--history-file` requires a path, not a flag".to_string());
            }
            if flags.no_history {
                return Err(
                    "`--no-history` and `--history-file` cannot be used together".to_string(),
                );
            }
            if flags.history_file.is_some() {
                return Err("`--history-file` cannot be specified more than once".to_string());
            }
            flags.history_file = Some(PathBuf::from(value));
            Ok(Some(2))
        }
        _ if text.starts_with("--history-file=") => {
            let path = &text["--history-file=".len()..];
            if path.is_empty() {
                return Err("`--history-file` requires a non-empty path".to_string());
            }
            if flags.no_history {
                return Err(
                    "`--no-history` and `--history-file` cannot be used together".to_string(),
                );
            }
            if flags.history_file.is_some() {
                return Err("`--history-file` cannot be specified more than once".to_string());
            }
            flags.history_file = Some(PathBuf::from(path));
            Ok(Some(1))
        }
        _ => Ok(None),
    }
}

/// Capabilities advertised by a build's shell help page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpCapabilities {
    /// Build supports remote loading flags.
    pub remote: bool,
    /// Build supports npm policy flags.
    pub npm: bool,
    /// Build supports `--allow-native` (`vaeljs` with `native-addons`).
    pub native_addons: bool,
}

/// Returns the detailed `repl --help` page for the current build's capabilities.
#[must_use]
pub fn shell_help(prog_name: &str, capabilities: HelpCapabilities) -> String {
    let mut options = String::new();
    options.push_str("  --config <path>      use an explicit vael.jsonc or vael.json\n");
    options.push_str("  --no-config          disable vael.jsonc/vael.json discovery\n");
    if capabilities.remote {
        options.push_str(
            "  --allow-remote       allow https:, gh:, github:, jsr:, and npm: fetches\n",
        );
        options.push_str(
            "  --no-allow-remote    force remote loading off, overriding VAELJS_ALLOW_REMOTE\n",
        );
    }
    if capabilities.npm {
        options
            .push_str("  --no-npm             disable npm: and package.json module resolution\n");
        options.push_str(
            "  --no-npm-cjs         reject CommonJS package files while keeping npm: ESM\n",
        );
        options.push_str("  --frozen-lockfile    refuse npm resolutions not pinned in vael.lock\n");
        options.push_str("  --no-peer            do not auto-install missing peer dependencies\n");
        options
            .push_str("  --offline            serve npm packages from the cache; refuse network\n");
    }
    if capabilities.native_addons {
        options
            .push_str("  --allow-native       authorize trusted local .node code (local-only)\n");
    }
    options.push_str(
        "  --only-explicit      use only CLI permission flags (ignore VAELJS_* env and vael.jsonc permissions)\n",
    );
    options.push_str(
        "  --allow-<domain>     grant a permission domain (e.g. --allow-env=read@glob:APP_*)\n",
    );
    options.push_str(
        "  --deny-<domain>      deny a permission domain (e.g. --deny-fs=write@path:./secret)\n",
    );
    options.push_str("  --allow-all/--deny-all  grant/deny every permission domain\n");
    options.push_str("  --no-node-compat     disable built-in node:* compatibility modules\n");
    options
        .push_str("  --node-globals       install Node.js globals on globalThis (default: off)\n");
    options.push_str(
        "  --no-node-globals    force Node.js globals off, overriding VAELJS_NODE_GLOBALS\n",
    );
    options.push_str("  --no-history         disable persistent history (memory only)\n");
    options
        .push_str("  --history-file <path> use an explicit history file (not with --no-history)\n");
    options.push_str("  --no-color           disable REPL styling only\n");
    options.push_str("  -h, --help           show this help\n");
    format!(
        "\
{prog_name} repl [options]
Interactive VaelJS shell (also started by `{prog_name}` with no arguments on a terminal).

Usage:
  {prog_name} [KEY=VALUE...] [runtime-options] repl [runtime-options] [shell-options]

Options:
{options}
History precedence: --history-file, then nonempty VAEL_REPL_HISTORY, then
$XDG_STATE_HOME/vaeljs/repl_history (or $HOME/.local/state/vaeljs/repl_history).
History is plaintext and may contain sensitive input. --no-history and an empty
VAEL_REPL_HISTORY disable disk history completely.

With non-TTY stdin, `repl` is an explicit batch session: one realm, one turn per
complete input, no prompts, no disk history, and no automatic replay. Use .exit
or Ctrl+D to leave; .save writes a source transcript, not a state snapshot.
Pressing Ctrl+C while code is running interrupts it and discards the realm
(bindings and pending work are reset; history is kept).
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn shell_options_parse_and_reject_conflicts() {
        let args =
            |values: &[&str]| -> Vec<OsString> { values.iter().map(OsString::from).collect() };
        let mut flags = ShellFlags::default();
        let list = args(&["--history-file", "notes/history", "--no-color"]);
        assert_eq!(consume_shell_option(&list, 0, &mut flags), Ok(Some(2)));
        assert_eq!(flags.history_file, Some(PathBuf::from("notes/history")));
        assert_eq!(consume_shell_option(&list, 2, &mut flags), Ok(Some(1)));
        assert!(flags.no_color);
        let conflict = args(&["--no-history"]);
        assert!(consume_shell_option(&conflict, 0, &mut flags).is_err());
        let mut flags2 = ShellFlags::default();
        assert!(consume_shell_option(&conflict, 0, &mut flags2).is_ok());
        assert!(flags2.no_history);
        let missing = args(&["--history-file"]);
        assert!(consume_shell_option(&missing, 0, &mut flags2).is_err());
        let switch = args(&["--history-file", "--no-color"]);
        assert!(consume_shell_option(&switch, 0, &mut flags2).is_err());
    }
}
