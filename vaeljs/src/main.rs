//! Command-line entry point for vaeljs.

// CLI startup applies inline environment assignments through the unsafe
// process-env boundary; `apply_inline_env` carries the localized allow and
// documents the single-threaded startup invariant. Every other item stays
// unsafe-free.
#![deny(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vaeljs_core::Error;
use vaeljs_core::ImportResolver;
#[cfg(feature = "npm")]
use vaeljs_core::NpmOptions;
use vaeljs_core::RemoteOptions;
use vaeljs_core::Runtime;
use vaeljs_core::RuntimeOptions;
use vaeljs_core::TestReport;
use vaeljs_dts::Profile;
use vaeljs_manifest::{
    Compat, CompatCapabilities, EffectiveCompat, EntryConfig, EntryDiscovery, LoadedConfig,
    MANIFEST_FILE_NAMES, Manifest,
};

mod add_install_cli;
#[cfg(feature = "vael-db")]
mod db_cli;
mod repl_cli;
mod tasks_cli;

/// Default program name shown when `argv[0]` is missing or unusable.
const DEFAULT_PROG_NAME: &str = "vjs";
/// Exit code for a module that failed while loading or running.
pub(crate) const EXIT_RUNTIME_FAILURE: u8 = 1;
/// Exit code for a command vjs could not start.
pub(crate) const EXIT_STARTUP_FAILURE: u8 = 2;

/// Persistent remote-loading setting for both run and test commands.
///
/// This is the only command-line setting: help, version, the `test` subcommand,
/// and input paths are actions rather than persisted preferences, so they have
/// no `VAELJS_` variables.
const ALLOW_REMOTE_ENV: &str = "VAELJS_ALLOW_REMOTE";
const NODE_GLOBALS_ENV: &str = "VAELJS_NODE_GLOBALS";

/// Derives the CLI program name from `argv[0]`, falling back to `default`.
fn program_name_from_arg0(arg0: Option<&OsStr>, default: &str) -> String {
    let Some(raw) = arg0 else {
        return default.to_string();
    };
    let Some(file_name) = Path::new(raw).file_name().and_then(OsStr::to_str) else {
        return default.to_string();
    };
    let Some(base) = file_name.rsplit(['/', '\\']).next() else {
        return default.to_string();
    };
    let name = if base.len() >= 4 && base.as_bytes()[base.len() - 4..].eq_ignore_ascii_case(b".exe")
    {
        &base[..base.len() - 4]
    } else {
        base
    };
    if name.is_empty() || name.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        default.to_string()
    } else {
        name.to_string()
    }
}

fn initial_dispatch_args(raw_args: &[OsString], stdin_is_terminal: bool) -> Vec<OsString> {
    if raw_args.is_empty() && stdin_is_terminal {
        vec![OsString::from("repl")]
    } else {
        raw_args.to_vec()
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let prog_name = program_name_from_arg0(args.next().as_deref(), DEFAULT_PROG_NAME);
    let raw_args: Vec<OsString> = args.collect();
    let dispatch_args = initial_dispatch_args(&raw_args, std::io::stdin().is_terminal());
    let command = match parse_args(dispatch_args) {
        Ok(command) => command,
        Err(message) => return startup_parse_failure(&prog_name, &raw_args, &message),
    };

    match command {
        Command::Help => {
            print!("{}", help(&prog_name));
            ExitCode::SUCCESS
        }
        Command::Version => {
            println!("vjs {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Command::Run {
            local_cjs_root,
            input,
            script_args,
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            permissions,
        } => {
            if let Err(message) = apply_inline_env(&env) {
                return startup_failure(&prog_name, &message);
            }
            let allow_remote = match resolve_allow_remote(allow_remote) {
                Ok(allow_remote) => allow_remote,
                Err(message) => return startup_failure(&prog_name, &message),
            };
            match CompatInputs::snapshot(node_globals, node_compat, npm) {
                Ok(compat) => run(
                    &prog_name,
                    (input, script_args),
                    allow_remote,
                    &config,
                    npm,
                    compat,
                    local_cjs_root,
                    permissions,
                ),
                Err(message) => startup_failure(&prog_name, &message),
            }
        }
        Command::Test {
            patterns,
            filter,
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            permissions,
        } => {
            if let Err(message) = apply_inline_env(&env) {
                return startup_failure(&prog_name, &message);
            }
            let allow_remote = match resolve_allow_remote(allow_remote) {
                Ok(allow_remote) => allow_remote,
                Err(message) => return startup_failure(&prog_name, &message),
            };
            match CompatInputs::snapshot(node_globals, node_compat, npm) {
                Ok(compat) => run_tests(
                    &prog_name,
                    &patterns,
                    filter.as_deref(),
                    allow_remote,
                    &config,
                    npm,
                    compat,
                    permissions,
                ),
                Err(message) => startup_failure(&prog_name, &message),
            }
        }
        Command::Types { profile, out_dir } => run_types(&prog_name, profile, out_dir.as_deref()),
        Command::TypesHelp => {
            print!("{}", types_help(&prog_name));
            ExitCode::SUCCESS
        }
        Command::ReplHelp => {
            print!(
                "{}",
                repl_cli::help(
                    &prog_name,
                    vaeljs_std::repl::HelpCapabilities {
                        remote: true,
                        npm: cfg!(feature = "npm"),
                        native_addons: cfg!(feature = "native-addons"),
                    }
                )
            );
            ExitCode::SUCCESS
        }
        Command::Repl {
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            shell,
            permissions,
        } => {
            if let Err(message) = apply_inline_env(&env) {
                return startup_failure(&prog_name, &message);
            }
            let allow_remote = match resolve_allow_remote(allow_remote) {
                Ok(allow_remote) => allow_remote,
                Err(message) => return startup_failure(&prog_name, &message),
            };
            match CompatInputs::snapshot(node_globals, node_compat, npm) {
                Ok(compat) => repl_cli::run(
                    &prog_name,
                    allow_remote,
                    &config,
                    npm,
                    compat,
                    shell,
                    permissions,
                ),
                Err(message) => startup_failure(&prog_name, &message),
            }
        }
        Command::Lsp {
            profile,
            node_compat,
            config,
            project,
            env,
        } => {
            if let Err(message) = apply_inline_env(&env) {
                return startup_failure(&prog_name, &message);
            }
            run_lsp(
                &prog_name,
                profile,
                node_compat,
                &config,
                project.as_deref(),
            )
        }
        Command::LspParseWorker { env } => {
            if let Err(message) = apply_inline_env(&env) {
                return startup_failure(&prog_name, &message);
            }
            run_lsp_parse_worker(&prog_name)
        }
        Command::LspHelp => {
            print!("{}", lsp_help(&prog_name));
            ExitCode::SUCCESS
        }
        Command::TasksHelp => {
            print!("{}", tasks_cli::tasks_help(&prog_name));
            ExitCode::SUCCESS
        }
        Command::TasksList { config } => tasks_cli::list_tasks(&prog_name, &config),
        Command::TasksRun {
            from_subcommand,
            name,
            args,
            config,
            env,
        } => tasks_cli::run_tasks(&prog_name, &config, &name, &args, &env, from_subcommand),
        Command::AddHelp => {
            print!("{}", add_install_cli::add_help(&prog_name));
            ExitCode::SUCCESS
        }
        Command::InstallHelp => {
            print!("{}", add_install_cli::install_help(&prog_name));
            ExitCode::SUCCESS
        }
        #[cfg(feature = "npm")]
        Command::Add(args) => add_install_cli::run_add(&prog_name, &args),
        #[cfg(feature = "npm")]
        Command::Install(args) => add_install_cli::run_install(&prog_name, &args),
        #[cfg(feature = "vael-db")]
        Command::Db { command, env } => {
            // Help pages are not executing commands and must not mutate the environment.
            if !matches!(
                command,
                db_cli::DbCommand::DbHelp
                    | db_cli::DbCommand::MigrateHelp
                    | db_cli::DbCommand::SubcommandHelp(_)
            ) && let Err(message) = apply_inline_env(&env)
            {
                return startup_failure(&prog_name, &message);
            }
            db_cli::run_db_command(&prog_name, command)
        }
    }
}

fn startup_failure(prog_name: &str, message: &str) -> ExitCode {
    let message = vaeljs_std::repl::sanitize_terminal_text(message);
    eprintln!("{prog_name}: {message}");
    eprintln!("Try '{prog_name} --help'.");
    ExitCode::from(EXIT_STARTUP_FAILURE)
}

fn startup_parse_failure(prog_name: &str, raw_args: &[OsString], message: &str) -> ExitCode {
    #[cfg(feature = "vael-db")]
    {
        if db_args_want_json(raw_args) {
            eprintln!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "code": "usage",
                    "error": message,
                })
            );
            return ExitCode::from(EXIT_STARTUP_FAILURE);
        }
    }
    #[cfg(not(feature = "vael-db"))]
    let _ = raw_args;
    startup_failure(prog_name, message)
}

/// Whether a failed parse of `raw_args` should emit the `db` JSON usage envelope.
///
/// Leading inline `KEY=VALUE` assignments are skipped with the same `KEY=` rule
/// as argument parsing, including a valid `KEY=` prefix whose value contains NUL
/// or non-UTF-8 bytes. Global options that take a separate value (`--config`,
/// `-e`, `--eval`) are skipped together with that value, so a path cannot be
/// mistaken for the command name. The check never echoes argument text.
#[cfg(feature = "vael-db")]
fn db_args_want_json(raw_args: &[OsString]) -> bool {
    let mut seen_db = false;
    let mut seen_json = false;
    let mut index = 0;
    while index < raw_args.len() {
        let arg = &raw_args[index];
        if !seen_db {
            if let Some(text) = arg.to_str()
                && global_option_takes_value(text)
            {
                index += 1;
                if index < raw_args.len() {
                    index += 1;
                }
                continue;
            }
            if is_leading_inline_env(arg) {
                index += 1;
                continue;
            }
            if let Some(text) = arg.to_str() {
                if text == "--json" {
                    seen_json = true;
                }
                if !text.starts_with('-') {
                    if text == "db" {
                        seen_db = true;
                    } else {
                        return false;
                    }
                }
            } else {
                return false;
            }
        } else if arg.to_str() == Some("--json") {
            seen_json = true;
        }
        index += 1;
    }
    seen_db && seen_json
}

/// True when `text` is a global option whose next argument is a value, not a command.
#[cfg(feature = "vael-db")]
fn global_option_takes_value(text: &str) -> bool {
    matches!(text, "--config" | "-e" | "--eval")
}

/// True when `arg` is an inline `KEY=VALUE` the top-level parser would consume.
///
/// A NUL or non-UTF-8 value still matches. Parsing recognizes the `KEY=` prefix
/// before it rejects the value, so a secret there must not change whether a
/// later `db --json` parse error is JSON.
#[cfg(feature = "vael-db")]
fn is_leading_inline_env(arg: &OsStr) -> bool {
    if let Some(text) = arg.to_str() {
        if text.starts_with('-') {
            return false;
        }
        let Some((key, _)) = text.split_once('=') else {
            return false;
        };
        return is_env_key(key);
    }
    os_arg_has_env_key_prefix(arg)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NpmFlags {
    enabled: bool,
    frozen_lockfile: bool,
    auto_install_peers: bool,
    offline: bool,
    npm_cjs: bool,
    allow_native: bool,
}

impl Default for NpmFlags {
    fn default() -> Self {
        Self {
            enabled: true,
            frozen_lockfile: false,
            auto_install_peers: true,
            offline: false,
            npm_cjs: true,
            allow_native: false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Run {
        input: Input,
        local_cjs_root: Option<PathBuf>,
        script_args: Vec<OsString>,
        allow_remote: AllowRemote,
        config: ConfigChoice,
        npm: NpmFlags,
        node_compat: bool,
        node_globals: NodeGlobals,
        /// Inline `KEY=VALUE` assignments, in order. The last write of a key wins.
        env: Vec<(String, String)>,
        permissions: CliPermissions,
    },
    Test {
        patterns: Vec<String>,
        /// Optional substring filter applied to each test name.
        filter: Option<String>,
        allow_remote: AllowRemote,
        config: ConfigChoice,
        npm: NpmFlags,
        node_compat: bool,
        node_globals: NodeGlobals,
        /// Inline `KEY=VALUE` assignments, in order. The last write of a key wins.
        env: Vec<(String, String)>,
        permissions: CliPermissions,
    },
    Types {
        profile: Profile,
        out_dir: Option<PathBuf>,
    },
    TypesHelp,
    Lsp {
        profile: Profile,
        node_compat: bool,
        config: ConfigChoice,
        project: Option<PathBuf>,
        /// Inline `KEY=VALUE` assignments, in order. The last write of a key wins.
        env: Vec<(String, String)>,
    },
    LspParseWorker {
        /// Inline `KEY=VALUE` assignments, in order. The last write of a key wins.
        env: Vec<(String, String)>,
    },
    LspHelp,
    /// `tasks -h` / `tasks --help`. Does not mutate the environment.
    TasksHelp,
    /// `tasks` with no name. Does not mutate the environment.
    TasksList {
        /// Manifest selection.
        config: ConfigChoice,
    },
    /// A task run, from `tasks <name>` or top-level shorthand.
    TasksRun {
        /// Whether `tasks run` alias resolution is allowed.
        from_subcommand: bool,
        /// Task name.
        name: String,
        /// Arguments forwarded to the requested task only.
        args: Vec<String>,
        /// Manifest selection.
        config: ConfigChoice,
        /// Inline `KEY=VALUE` pairs passed to every scheduled task via the runner.
        env: Vec<(String, String)>,
    },
    #[cfg(feature = "vael-db")]
    Db {
        command: db_cli::DbCommand,
        /// Inline `KEY=VALUE` assignments, in order. The last write of a key wins.
        env: Vec<(String, String)>,
    },
    /// `add -h` / `add --help`.
    AddHelp,
    /// `install -h` / `install --help`.
    InstallHelp,
    /// Add packages and update `vael.lock`.
    #[cfg(feature = "npm")]
    Add(add_install_cli::AddArgs),
    /// Cache declared dependencies into `vael.lock`.
    #[cfg(feature = "npm")]
    Install(add_install_cli::InstallArgs),
    Repl {
        allow_remote: AllowRemote,
        config: ConfigChoice,
        npm: NpmFlags,
        node_compat: bool,
        node_globals: NodeGlobals,
        env: Vec<(String, String)>,
        shell: vaeljs_std::repl::ShellFlags,
        permissions: CliPermissions,
    },
    ReplHelp,
    Help,
    Version,
}

/// The `vael.jsonc` manifest selection made on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigChoice {
    Auto,
    Disabled,
    Explicit(PathBuf),
}

impl ConfigChoice {
    pub(crate) fn set_explicit(&mut self, path: PathBuf) -> Result<(), String> {
        match self {
            Self::Auto => {
                *self = Self::Explicit(path);
                Ok(())
            }
            Self::Disabled => {
                Err("`--config` and `--no-config` cannot be used together".to_string())
            }
            Self::Explicit(_) => Err("`--config` cannot be specified more than once".to_string()),
        }
    }

    pub(crate) fn set_disabled(&mut self) -> Result<(), String> {
        match self {
            Self::Auto | Self::Disabled => {
                *self = Self::Disabled;
                Ok(())
            }
            Self::Explicit(_) => {
                Err("`--config` and `--no-config` cannot be used together".to_string())
            }
        }
    }
}

/// The remote-loading choice made on the command line.
///
/// `Unspecified` leaves the decision to [`ALLOW_REMOTE_ENV`], which defaults to
/// disabled. `Enabled` and `Disabled` are explicit choices and override a valid
/// environment setting; the setting is still validated so a typo cannot hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AllowRemote {
    Unspecified,
    Enabled,
    Disabled,
}

impl AllowRemote {
    /// Records one explicit flag, rejecting a contradiction.
    fn choose(&mut self, requested: Self) -> Result<(), String> {
        if *self != Self::Unspecified && *self != requested {
            return Err(
                "`--allow-remote` and `--no-allow-remote` cannot be used together".to_string(),
            );
        }
        *self = requested;
        Ok(())
    }
}

/// Explicit runtime permission flags collected from the command line:
/// `--only-explicit` plus validated `--allow-*`/`--deny-*` permission
/// flags (excluding the independent host switches `--allow-remote`,
/// `--no-allow-remote`, `--allow-scripts`, `--deny-lifecycle-scripts`,
/// and the bare legacy `--allow-native` switch).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CliPermissions {
    pub(crate) only_explicit: bool,
    pub(crate) flags: Vec<String>,
}

impl CliPermissions {
    fn present(&self) -> bool {
        self.only_explicit || !self.flags.is_empty()
    }

    fn reject_on(&self, command: &str) -> Result<(), String> {
        if self.present() {
            Err(format!(
                "`{command}` does not accept runtime permission flags (`--only-explicit`, `--allow-*`, `--deny-*`)"
            ))
        } else {
            Ok(())
        }
    }
}

/// Returns whether `text` is a runtime permission flag in the
/// `--allow-<domain>...` / `--deny-<domain>...` / `--only-explicit` grammar.
/// The independent host switches are deliberately excluded by exact
/// spelling before any prefix dispatch.
pub(crate) fn is_permission_flag(text: &str) -> bool {
    if matches!(
        text,
        "--allow-remote"
            | "--no-allow-remote"
            | "--allow-scripts"
            | "--deny-lifecycle-scripts"
            | "--allow-native"
    ) {
        return false;
    }
    text == "--only-explicit"
        || text == "--allow-all"
        || text == "--deny-all"
        || text == "--policy"
        || text.starts_with("--policy=")
        || text.starts_with("--allow-")
        || text.starts_with("--deny-")
}

/// Validates and records one permission flag. Invalid syntax is a startup
/// (exit 2) error at parse time.
pub(crate) fn record_permission_flag(text: &str, cli: &mut CliPermissions) -> Result<(), String> {
    if text == "--only-explicit" {
        cli.only_explicit = true;
        return Ok(());
    }
    if text == "--policy" || text.starts_with("--policy=") {
        return Err(
            "`--policy` policy scripts are not yet supported: refusing to start with an \
             explicit policy script"
                .to_string(),
        );
    }
    vaeljs_module_policy::permissions::parse_cli_permission_flag(text, &startup_cwd_path()?)
        .map_err(|error| format!("invalid permission flag `{text}`: {}", error.message()))?;
    cli.flags.push(text.to_owned());
    Ok(())
}

/// The absolute startup working directory anchoring relative permission
/// selectors and environment-variable rules. A failed lookup is a
/// startup error (exit 2 at the callers) rather than a silent fallback
/// to `/`, which would anchor every relative selector at the wrong root.
pub(crate) fn startup_cwd_path() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot determine current working directory: {error}"))?;
    // Canonicalize so an 8.3 short-name cwd (for example
    // `C:\\Users\\RUNNER~1\\...` on Windows CI runners, where the
    // tilde component is rejected in permission selectors) expands to
    // its long form, and symlinked temp roots (for example `/var` ->
    // `/private/var` on macOS) resolve before anchoring selectors.
    // Windows `canonicalize` yields `\\?\\`-verbatim paths; strip
    // that prefix so selectors see ordinary absolute paths, matching
    // `perm_state::startup_cwd` in the runtime.
    let canonical = std::fs::canonicalize(&cwd).unwrap_or(cwd);
    Ok(strip_windows_verbatim_prefix(&canonical))
}

/// Strips a Windows verbatim (`\\?\\`) prefix from a canonicalized path
/// (`\\?\\UNC\\server\\share` becomes `\\\\server\\share`). Pure
/// lexical transform. Lossless: non-UTF-8 paths are returned
/// unchanged, and a plain (`\\?\` / `//?/`) prefix is stripped only
/// before a drive-absolute remainder (`[A-Za-z]:\` or `[A-Za-z]:/`).
fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    for (verbatim, unc) in [(r"\\?\UNC\", r"\\"), ("//?/UNC/", "//")] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            return PathBuf::from(format!("{unc}{rest}"));
        }
    }
    for verbatim in [r"\\?\", "//?/"] {
        if let Some(rest) = text.strip_prefix(verbatim) {
            if rest.len() >= 3
                && rest.as_bytes()[0].is_ascii_alphabetic()
                && rest.as_bytes()[1] == b':'
                && matches!(rest.as_bytes()[2], b'\\' | b'/')
            {
                return PathBuf::from(rest);
            }
            return path.to_path_buf();
        }
    }
    path.to_path_buf()
}

const RECOGNIZED_PERMISSION_ENV_KEYS: [&str; 18] = [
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

fn is_recognized_permission_env_key(key: &str) -> bool {
    RECOGNIZED_PERMISSION_ENV_KEYS.iter().any(|known| {
        #[cfg(windows)]
        {
            key.eq_ignore_ascii_case(known)
        }
        #[cfg(not(windows))]
        {
            key == *known
        }
    })
}

/// Collects the recognized `VAELJS_*` permission environment variables
/// once from the process OS environment. A non-UTF-8 value for any
/// recognized permission key is a startup error (fail closed) rather
/// than being silently dropped.
fn permission_env_entries() -> Result<Vec<(String, String)>, String> {
    let mut entries = Vec::new();
    for (key, value) in std::env::vars_os() {
        let Some(key) = key.to_str() else {
            continue;
        };
        if !key.to_ascii_uppercase().starts_with("VAELJS_") {
            continue;
        }
        match value.to_str() {
            Some(value) => entries.push((key.to_owned(), value.to_owned())),
            None if is_recognized_permission_env_key(key) => {
                return Err(format!("environment variable `{key}` must be valid UTF-8"));
            }
            None => continue,
        }
    }
    Ok(entries)
}

/// Resolves the effective permission engine for one run.
///
/// With no CLI permission flags, no `--only-explicit`, no `VAELJS_*`
/// permission variables, and no manifest `permissions` block, this is the
/// sealed `allow_all` fast path (zero behavior change for existing
/// scripts). When any input is present, CLI, environment, and active
/// local manifest layers compose via `compose_cli_permissions` with
/// revocation enabled (a purely unconditional `--allow-all` composition
/// keeps the sealed fast path instead). `--only-explicit` discards the
/// environment and manifest layers entirely.
pub(crate) fn resolve_cli_permissions(
    cli: &CliPermissions,
    manifest_layers: Vec<vaeljs_module_policy::permissions::ManifestPermissionLayer>,
    remote_run: bool,
) -> Result<std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>, String> {
    use vaeljs_module_policy::permissions::{
        EnvPermissionConfig, LauncherPermissionInputs, ManifestPermissionMode, PermissionEngine,
        PermissionLayer, compose_cli_permissions, parse_env_permissions,
    };
    let cwd = startup_cwd_path()?;
    let env_config = if cli.only_explicit {
        EnvPermissionConfig::default()
    } else {
        let entries = permission_env_entries()?;
        parse_env_permissions(entries.iter().map(|(k, v)| (k.as_str(), v.as_str())), &cwd)
            .map_err(|error| format!("invalid permission environment: {}", error.message()))?
    };
    let manifest_layers = if remote_run || cli.only_explicit {
        Vec::new()
    } else {
        manifest_layers
    };
    let any_present = cli.present()
        || env_config.has_any_rule
        || env_config.policy_path.is_some()
        || !manifest_layers.is_empty();
    if !any_present {
        return Ok(std::sync::Arc::new(PermissionEngine::allow_all()));
    }
    let mut cli_layer = PermissionLayer::closed();
    for flag in &cli.flags {
        let rule = vaeljs_module_policy::permissions::parse_cli_permission_flag(flag, &cwd)
            .map_err(|error| format!("invalid permission flag `{flag}`: {}", error.message()))?;
        cli_layer
            .insert_rule(rule)
            .map_err(|error| format!("invalid permission flag `{flag}`: {}", error.message()))?;
    }
    let composed = compose_cli_permissions(LauncherPermissionInputs {
        only_explicit: cli.only_explicit,
        env_config,
        manifest_mode: ManifestPermissionMode::ActiveLocal,
        manifest_layers,
        cli_layer,
        cli_policy: None,
    })
    .map_err(|error| format!("invalid permissions: {}", error.message()))?;
    if composed.policy_path.is_some() {
        return Err(
            "`--policy`/`VAELJS_POLICY` policy scripts are not yet supported: refusing to \
             start with an explicit policy script"
                .to_string(),
        );
    }
    let engine = if composed.policy.is_unrestricted_fast_path() {
        PermissionEngine::allow_all()
    } else {
        PermissionEngine::builder(composed.policy)
            .with_revocation(true)
            .try_build()
            .map_err(|error| format!("invalid permissions: {}", error.message()))?
    };
    engine.lock();
    Ok(std::sync::Arc::new(engine))
}

/// The Node.js global-installer choice made on the command line.
///
/// `Unspecified` leaves the decision to [`NODE_GLOBALS_ENV`], which defaults to
/// disabled. `Enabled` and `Disabled` are explicit choices and override a valid
/// environment setting; the setting is still validated so a typo cannot hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeGlobals {
    Unspecified,
    Enabled,
    Disabled,
}

impl NodeGlobals {
    /// Records one explicit flag, rejecting a contradiction.
    fn choose(&mut self, requested: Self) -> Result<(), String> {
        if *self != Self::Unspecified && *self != requested {
            return Err(
                "`--node-globals` and `--no-node-globals` cannot be used together".to_string(),
            );
        }
        *self = requested;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct CompatInputs {
    cli: Compat,
    env: Option<bool>,
    capabilities: CompatCapabilities,
}

impl CompatInputs {
    fn snapshot(choice: NodeGlobals, node_compat: bool, npm: NpmFlags) -> Result<Self, String> {
        let env = std::env::var_os(NODE_GLOBALS_ENV)
            .map(|value| parse_boolean_env(NODE_GLOBALS_ENV, &value))
            .transpose()?;
        Ok(Self {
            cli: Compat {
                node_globals: match choice {
                    NodeGlobals::Unspecified => None,
                    NodeGlobals::Enabled => Some(true),
                    NodeGlobals::Disabled => Some(false),
                },
                node_compat: (!node_compat).then_some(false),
                npm_cjs: (!npm.npm_cjs).then_some(false),
            },
            env,
            capabilities: CompatCapabilities {
                node_compat: cfg!(feature = "node-compat"),
                npm_enabled: cfg!(feature = "npm") && npm.enabled,
            },
        })
    }

    fn resolve(self, config: Compat) -> Result<EffectiveCompat, String> {
        config
            .resolve(self.cli, self.env, self.capabilities)
            .map_err(|err| err.to_string())
    }
}

fn reject_node_globals_conflict(
    node_globals: NodeGlobals,
    node_compat: bool,
) -> Result<(), String> {
    if node_globals == NodeGlobals::Enabled && !node_compat {
        Err("`--node-globals` cannot be used with `--no-node-compat`".to_string())
    } else {
        Ok(())
    }
}

fn reject_node_globals_flag(command: &str, node_globals: NodeGlobals) -> Result<(), String> {
    if node_globals != NodeGlobals::Unspecified {
        Err(format!(
            "`{command}` does not accept `--node-globals` or `--no-node-globals`"
        ))
    } else {
        Ok(())
    }
}

/// Resolves the effective remote-loading setting.
///
/// A command-line flag wins over a valid environment setting. The environment
/// variable is validated either way, so a malformed persisted setting is a
/// startup failure rather than something a flag silently masks.
fn resolve_allow_remote(choice: AllowRemote) -> Result<bool, String> {
    let configured = match std::env::var_os(ALLOW_REMOTE_ENV) {
        Some(value) => parse_boolean_env(ALLOW_REMOTE_ENV, &value)?,
        None => false,
    };
    Ok(match choice {
        AllowRemote::Unspecified => configured,
        AllowRemote::Enabled => true,
        AllowRemote::Disabled => false,
    })
}

/// Parses an explicit boolean environment setting.
///
/// Only `1`, `0`, `true`, and `false` are accepted, case-insensitively for the
/// words. Anything else, including an empty or non-Unicode value, is a startup
/// error. The message names the variable and the accepted values but never
/// echoes the value, so a misplaced secret cannot leak through a typo.
fn parse_boolean_env(name: &str, value: &std::ffi::OsStr) -> Result<bool, String> {
    let Some(text) = value.to_str() else {
        return Err(boolean_env_error(name));
    };
    if text == "1" || text.eq_ignore_ascii_case("true") {
        return Ok(true);
    }
    if text == "0" || text.eq_ignore_ascii_case("false") {
        return Ok(false);
    }
    Err(boolean_env_error(name))
}

fn boolean_env_error(name: &str) -> String {
    format!("invalid {name}: expected `1`, `0`, `true`, or `false`")
}

#[derive(Debug, PartialEq, Eq)]
enum Input {
    Path(PathBuf),
    Url(String),
    /// In-memory source from `-e` / `--eval`.
    Eval(String),
}

/// Applies inline `KEY=VALUE` assignments before any environment is read.
///
/// Must run on the main thread, before [`resolve_allow_remote`] and before a
/// [`Runtime`] is built, so `VAELJS_ALLOW_REMOTE`, `vael:os/env`, `node:process`,
/// and child processes all observe the same values. The last assignment of a
/// repeated key wins because writes happen in order. Errors name the key and
/// never echo the value.
#[allow(unsafe_code)]
fn apply_inline_env(assignments: &[(String, String)]) -> Result<(), String> {
    for (key, value) in assignments {
        // SAFETY: this runs on the main thread during CLI startup, before any
        // Tokio runtime, worker thread, or other host thread is created and
        // before any environment read, so the process is single-threaded with
        // respect to environment access for the duration of the mutation.
        unsafe { vaeljs_std::env::process::set(key, value) }.map_err(|error| match error {
            vaeljs_std::env::StdEnvError::NulValue => {
                "environment variable values must not contain NUL bytes".to_string()
            }
            other => format!("cannot set environment variable `{key}`: {other}"),
        })?;
    }
    Ok(())
}

/// Module identity for `-e` / `--eval`.
///
/// The `.vts` suffix selects erasable TypeScript stripping, so plain JavaScript
/// and type annotations both run. Anchoring the name to the working directory
/// makes relative imports, `import.meta.url`, and `vael.jsonc` / `package.json`
/// discovery resolve there. A missing working directory falls back to a
/// relative name.
fn eval_source_path() -> PathBuf {
    std::env::current_dir()
        .map(|dir| dir.join("[eval].vts"))
        .unwrap_or_else(|_| PathBuf::from("[eval].vts"))
}

/// Returns whether `key` is an ASCII environment name: `[A-Za-z_][A-Za-z0-9_]*`.
fn is_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_alphabetic() || first == b'_' => {}
        _ => return false,
    }
    bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Parses one inline `KEY=VALUE` argument.
///
/// Returns `Ok(None)` when `text` is not an assignment, so a path, URL, flag, or
/// subcommand keeps its existing meaning. A NUL in the value is rejected
/// without echoing the value.
fn inline_env_assignment(text: &str) -> Result<Option<(String, String)>, String> {
    if text.starts_with('-') {
        return Ok(None);
    }
    let Some((key, value)) = text.split_once('=') else {
        return Ok(None);
    };
    if !is_env_key(key) {
        return Ok(None);
    }
    if value.contains('\0') {
        return Err("environment variable values must not contain NUL bytes".to_string());
    }
    Ok(Some((key.to_string(), value.to_string())))
}

/// Raw bytes of `arg`, stopping at the first non-ASCII unit on Windows.
fn os_arg_bytes(arg: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        arg.as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        arg.encode_wide()
            .take_while(|unit| *unit <= 0x7f)
            .map(|unit| unit as u8)
            .collect()
    }
    #[cfg(not(any(unix, windows)))]
    {
        arg.to_str()
            .map(|text| text.as_bytes().to_vec())
            .unwrap_or_default()
    }
}

/// True when a non-UTF-8 argument has a valid ASCII `KEY=` prefix.
fn os_arg_has_env_key_prefix(arg: &OsStr) -> bool {
    let bytes = os_arg_bytes(arg);
    let Some(eq) = bytes.iter().position(|byte| *byte == b'=') else {
        return false;
    };
    let key = &bytes[..eq];
    if key.is_empty() {
        return false;
    }
    let first = key[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    key[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

fn os_arg_starts_with(arg: &OsStr, prefix: &str) -> bool {
    os_arg_bytes(arg).starts_with(prefix.as_bytes())
}

fn set_eval(slot: &mut Option<String>, code: String) -> Result<(), String> {
    if slot.is_some() {
        return Err("`-e`/`--eval` cannot be specified more than once".to_string());
    }
    *slot = Some(code);
    Ok(())
}

fn is_runtime_option_flag(text: &str) -> bool {
    matches!(
        text,
        "--allow-native"
            | "--allow-remote"
            | "--no-allow-remote"
            | "--node-globals"
            | "--no-node-globals"
            | "--no-npm"
            | "--no-npm-cjs"
            | "--frozen-lockfile"
            | "--no-peer"
            | "--offline"
            | "--no-node-compat"
            | "--no-config"
            | "--config"
    ) || text.starts_with("--config=")
        || is_permission_flag(text)
}

#[allow(clippy::too_many_arguments)]
fn consume_runtime_option(
    args: &[OsString],
    index: usize,
    allow_remote: &mut AllowRemote,
    node_globals: &mut NodeGlobals,
    config: &mut ConfigChoice,
    npm: &mut NpmFlags,
    node_compat: &mut bool,
    permissions: &mut CliPermissions,
) -> Result<Option<usize>, String> {
    #[cfg(not(feature = "npm"))]
    let _ = &npm;
    let Some(argument) = args.get(index) else {
        return Ok(None);
    };
    let Some(text) = argument.to_str() else {
        return Ok(None);
    };
    // Permission grammar is dispatched only after the exact host-switch
    // spellings above in `is_permission_flag` have been excluded.
    if is_permission_flag(text) {
        record_permission_flag(text, permissions)?;
        if text.starts_with("--allow-native=") {
            allow_native_flag(npm)?;
        }
        return Ok(Some(1));
    }
    match text {
        "--allow-native" => {
            allow_native_flag(npm)?;
            Ok(Some(1))
        }
        "--allow-remote" => {
            allow_remote.choose(AllowRemote::Enabled)?;
            Ok(Some(1))
        }
        "--no-allow-remote" => {
            allow_remote.choose(AllowRemote::Disabled)?;
            Ok(Some(1))
        }
        "--node-globals" => {
            node_globals.choose(NodeGlobals::Enabled)?;
            Ok(Some(1))
        }
        "--no-node-globals" => {
            node_globals.choose(NodeGlobals::Disabled)?;
            Ok(Some(1))
        }
        "--no-npm" => {
            #[cfg(not(feature = "npm"))]
            return Err("`--no-npm` requires `vaeljs` built with the `npm` feature".to_string());
            #[cfg(feature = "npm")]
            {
                npm.enabled = false;
                Ok(Some(1))
            }
        }
        "--frozen-lockfile" => {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--frozen-lockfile` requires `vaeljs` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.frozen_lockfile = true;
                Ok(Some(1))
            }
        }
        "--no-peer" => {
            #[cfg(not(feature = "npm"))]
            return Err("`--no-peer` requires `vaeljs` built with the `npm` feature".to_string());
            #[cfg(feature = "npm")]
            {
                npm.auto_install_peers = false;
                Ok(Some(1))
            }
        }
        "--no-npm-cjs" => {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--no-npm-cjs` requires `vaeljs` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.npm_cjs = false;
                Ok(Some(1))
            }
        }
        "--offline" => {
            #[cfg(not(feature = "npm"))]
            return Err("`--offline` requires `vaeljs` built with the `npm` feature".to_string());
            #[cfg(feature = "npm")]
            {
                npm.offline = true;
                Ok(Some(1))
            }
        }
        "--no-node-compat" => {
            *node_compat = false;
            Ok(Some(1))
        }
        "--no-config" => {
            config.set_disabled()?;
            Ok(Some(1))
        }
        "--config" => {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "`--config` requires a path".to_string())?;
            if value.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(value))?;
            Ok(Some(2))
        }
        _ if text.starts_with("--config=") => {
            let path = &text["--config=".len()..];
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(path))?;
            Ok(Some(1))
        }
        _ => Ok(None),
    }
}

fn parse_args(args: Vec<OsString>) -> Result<Command, String> {
    let mut root = None;
    let mut command = parse_args_with_local_root(args, &mut root)?;
    if let Some(root) = root {
        let Command::Run {
            input: Input::Path(_),
            local_cjs_root,
            ..
        } = &mut command
        else {
            return Err(
                "`--local-cjs-root` is only valid when running a local script file".to_string(),
            );
        };
        *local_cjs_root = Some(root);
    }
    Ok(command)
}

/// Look for an explicit local CJS grant in the option prefix after `run`.
fn has_local_cjs_root_option(mut args: &[OsString]) -> bool {
    while let Some((arg, rest)) = args.split_first() {
        match arg.to_str() {
            Some("--local-cjs-root") => return true,
            Some("--" | "-e" | "--eval") => return false,
            Some("--config") => args = rest.get(1..).unwrap_or_default(),
            Some(arg) if arg.starts_with("--") => args = rest,
            _ if os_arg_has_env_key_prefix(arg) => args = rest,
            _ => return false,
        }
    }
    false
}

fn parse_args_with_local_root(
    args: Vec<OsString>,
    root: &mut Option<PathBuf>,
) -> Result<Command, String> {
    let mut allow_remote = AllowRemote::Unspecified;
    let mut node_globals = NodeGlobals::Unspecified;
    let mut config = ConfigChoice::Auto;
    #[cfg_attr(not(feature = "npm"), allow(unused_mut))]
    let mut npm = NpmFlags::default();
    let mut node_compat = true;
    let mut permissions = CliPermissions::default();
    let mut eval: Option<String> = None;
    let mut env: Vec<(String, String)> = Vec::new();
    let mut add_prefix = add_install_cli::AddPrefix::default();
    let mut index = 0;
    let mut explicit_run = false;
    while let Some(argument) = args.get(index) {
        if add_install_cli::is_lifecycle_switch(argument) {
            return Err(add_install_cli::LIFECYCLE_POSITION.to_owned());
        }
        match argument.to_str() {
            Some("run")
                if !explicit_run
                    && eval.is_none()
                    && !is_regular_file(argument)
                    && (root.is_some() || has_local_cjs_root_option(&args[index + 1..]))
                    && !tasks_cli::task_defined("run", &config)? =>
            {
                // Use the alias only if the positional file/task lookup has no match.
                explicit_run = true;
                index += 1;
            }
            Some(text) if is_runtime_option_flag(text) => {
                if let Some(consumed) = consume_runtime_option(
                    &args,
                    index,
                    &mut allow_remote,
                    &mut node_globals,
                    &mut config,
                    &mut npm,
                    &mut node_compat,
                    &mut permissions,
                )? {
                    index += consumed;
                    continue;
                }
            }
            Some("--local-cjs-root") => {
                if root.is_some() {
                    return Err("`--local-cjs-root` cannot be specified more than once".to_string());
                }
                let dir = args
                    .get(index + 1)
                    .filter(|dir| !dir.is_empty() && !os_arg_starts_with(dir, "-"))
                    .ok_or_else(|| {
                        "`--local-cjs-root` requires a non-empty directory".to_string()
                    })?;
                *root = Some(PathBuf::from(dir));
                index += 2;
            }
            Some("--dev" | "-D") => {
                add_prefix.dev = true;
                index += 1;
            }
            Some("--name") => {
                let value = args
                    .get(index + 1)
                    .and_then(|arg| arg.to_str())
                    .ok_or_else(|| "`--name` requires an import key".to_string())?;
                if add_prefix.name.is_some() {
                    return Err("`--name` cannot be specified more than once".to_string());
                }
                add_prefix.name = Some(value.to_string());
                index += 2;
            }
            Some(value) if value.starts_with("--name=") => {
                if add_prefix.name.is_some() {
                    return Err("`--name` cannot be specified more than once".to_string());
                }
                add_prefix.name = Some(value["--name=".len()..].to_string());
                index += 1;
            }
            Some("--package-name") => {
                let value = args
                    .get(index + 1)
                    .and_then(|arg| arg.to_str())
                    .ok_or_else(|| "`--package-name` requires `@scope/name`".to_string())?;
                if add_prefix.package_name.is_some() {
                    return Err("`--package-name` cannot be specified more than once".to_string());
                }
                add_prefix.package_name = Some(value.to_string());
                index += 2;
            }
            Some(value) if value.starts_with("--package-name=") => {
                if add_prefix.package_name.is_some() {
                    return Err("`--package-name` cannot be specified more than once".to_string());
                }
                add_prefix.package_name = Some(value["--package-name=".len()..].to_string());
                index += 1;
            }
            Some("-e" | "--eval") => {
                let raw = args
                    .get(index + 1)
                    .ok_or_else(|| "`-e`/`--eval` requires code".to_string())?;
                let code = raw
                    .to_str()
                    .ok_or_else(|| "--eval code must be valid UTF-8".to_string())?;
                set_eval(&mut eval, code.to_string())?;
                index += 2;
            }
            Some(value) if value.starts_with("--eval=") => {
                set_eval(&mut eval, value["--eval=".len()..].to_string())?;
                index += 1;
            }
            Some(value) => {
                if eval.is_none()
                    && let Some(assignment) = inline_env_assignment(value)?
                {
                    env.push(assignment);
                    index += 1;
                    continue;
                }
                break;
            }
            None => {
                if os_arg_starts_with(argument, "--eval=") {
                    return Err("--eval code must be valid UTF-8".to_string());
                }
                if eval.is_none() && os_arg_has_env_key_prefix(argument) {
                    return Err("environment variable values must be valid UTF-8".to_string());
                }
                break;
            }
        }
    }
    let rest = &args[index..];
    if let Some(code) = eval {
        let script_args = match rest {
            [] => Vec::new(),
            [separator, trailing @ ..] if separator == "--" => trailing.to_vec(),
            _ => {
                return Err(
                    "`-e`/`--eval` cannot be combined with a file, URL, or subcommand".to_string(),
                );
            }
        };
        reject_node_globals_conflict(node_globals, node_compat)?;
        return Ok(Command::Run {
            local_cjs_root: None,
            input: Input::Eval(code),
            script_args,
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            permissions,
        });
    }
    let Some(first) = rest.first() else {
        return Err("no input file".to_string());
    };

    if explicit_run && !add_prefix.is_set() && !os_arg_starts_with(first, "-") {
        reject_node_globals_conflict(node_globals, node_compat)?;
        return Ok(file_command(
            (first, &rest[1..]),
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            permissions,
        ));
    }

    if let Some(option) = first.to_str() {
        if add_prefix.is_set() && option != "add" {
            return Err(
                "`--dev`, `--name`, and `--package-name` are only valid on add".to_string(),
            );
        }
        match option {
            "-h" | "--help" if rest.len() == 1 => return Ok(Command::Help),
            "-V" | "--version" if rest.len() == 1 => return Ok(Command::Version),
            "--" => {
                if rest.len() < 2 {
                    return Err("expected an input file after `--`".to_string());
                }
                reject_node_globals_conflict(node_globals, node_compat)?;
                return Ok(Command::Run {
                    local_cjs_root: None,
                    input: classify_input(&rest[1]),
                    script_args: rest[2..].to_vec(),
                    allow_remote,
                    config,
                    npm,
                    node_compat,
                    node_globals,
                    env,
                    permissions,
                });
            }
            "test" => {
                return parse_test_args(
                    &rest[1..],
                    allow_remote,
                    config,
                    npm,
                    node_compat,
                    node_globals,
                    env,
                    permissions,
                );
            }
            "types" => {
                // `types --help` is a help page, like `test --help`: leading
                // assignments and global flags must not reject it or mutate the
                // environment.
                if rest.len() == 2 && matches!(rest[1].to_str(), Some("-h" | "--help")) {
                    return Ok(Command::TypesHelp);
                }
                if !env.is_empty() {
                    return Err(
                        "`types` does not accept inline environment assignments".to_string()
                    );
                }
                reject_node_globals_conflict(node_globals, node_compat)?;
                permissions.reject_on("types")?;
                reject_node_globals_flag("types", node_globals)?;
                if allow_remote != AllowRemote::Unspecified
                    || config != ConfigChoice::Auto
                    || !node_compat
                {
                    return Err(
                        "`types` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--config`, or `--no-config`"
                            .to_string(),
                    );
                }
                if npm != NpmFlags::default() {
                    return Err(
                        "`types` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, `--offline`, or `--allow-native`"
                            .to_string(),
                    );
                }
                return parse_types_args(&rest[1..]);
            }
            "tasks" => {
                permissions.reject_on("tasks")?;
                return tasks_cli::parse_tasks_args(
                    &rest[1..],
                    config,
                    env,
                    allow_remote,
                    npm,
                    node_compat,
                    node_globals,
                )
                .map(tasks_command);
            }
            "repl" => {
                return repl_cli::parse_repl_args(
                    &rest[1..],
                    root.is_some(),
                    allow_remote,
                    node_globals,
                    config,
                    npm,
                    node_compat,
                    env,
                    permissions,
                );
            }
            "add" => {
                if rest.len() == 2 && matches!(rest[1].to_str(), Some("-h" | "--help")) {
                    return Ok(Command::AddHelp);
                }
                permissions.reject_on("add")?;
                reject_node_globals_flag("add", node_globals)?;
                if npm.allow_native {
                    return Err("`add` does not accept `--allow-native`".to_string());
                }
                #[cfg(not(feature = "npm"))]
                {
                    let _ = (config, npm, add_prefix);
                    return Err("`add` requires `vaeljs` built with the `npm` feature".to_string());
                }
                #[cfg(feature = "npm")]
                {
                    return add_install_cli::parse_add_args(&rest[1..], config, npm, add_prefix)
                        .map(Command::Add);
                }
            }
            "install" => {
                if rest.len() == 2 && matches!(rest[1].to_str(), Some("-h" | "--help")) {
                    return Ok(Command::InstallHelp);
                }
                permissions.reject_on("install")?;
                reject_node_globals_flag("install", node_globals)?;
                if npm.allow_native {
                    return Err("`install` does not accept `--allow-native`".to_string());
                }
                if add_install_cli::install_has_positional(&rest[1..]) {
                    return Err(add_install_cli::install_positionals());
                }
                #[cfg(not(feature = "npm"))]
                {
                    let _ = (config, npm);
                    return Err(
                        "`install` requires `vaeljs` built with the `npm` feature".to_string()
                    );
                }
                #[cfg(feature = "npm")]
                {
                    return add_install_cli::parse_install_args(
                        &rest[1..],
                        config,
                        npm.offline,
                        npm.frozen_lockfile,
                        npm.auto_install_peers,
                    )
                    .map(Command::Install);
                }
            }
            "lsp" => {
                permissions.reject_on("lsp")?;
                reject_node_globals_flag("lsp", node_globals)?;
                if allow_remote != AllowRemote::Unspecified {
                    return Err(
                        "`lsp` does not accept `--allow-remote` or `--no-allow-remote`".to_string(),
                    );
                }
                if npm != NpmFlags::default() {
                    return Err(
                        "`lsp` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, `--offline`, or `--allow-native`"
                            .to_string(),
                    );
                }
                return parse_lsp_args(&rest[1..], config, node_compat, env);
            }
            "db" => {
                reject_lifecycle_options(&rest[1..])?;
                permissions.reject_on("db")?;
                reject_node_globals_flag("db", node_globals)?;
                if allow_remote != AllowRemote::Unspecified {
                    return Err(
                        "`db` does not accept `--allow-remote` or `--no-allow-remote`".to_string(),
                    );
                }
                if !node_compat {
                    return Err("`db` does not accept `--no-node-compat`".to_string());
                }
                if npm != NpmFlags::default() {
                    return Err(
                        "`db` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, `--offline`, or `--allow-native`"
                            .to_string(),
                    );
                }
                #[cfg(not(feature = "vael-db"))]
                {
                    let _ = (config, env);
                    return Err(
                        "`db` commands require `vaeljs` built with the `vael-db` feature"
                            .to_string(),
                    );
                }
                #[cfg(feature = "vael-db")]
                return db_cli::parse_db_args(&rest[1..], config)
                    .map(|command| Command::Db { command, env });
            }
            _ => {}
        }
    }

    if add_prefix.is_set() {
        return Err("`--dev`, `--name`, and `--package-name` are only valid on add".to_string());
    }
    finish_positional(
        first,
        rest,
        allow_remote,
        config,
        npm,
        node_compat,
        node_globals,
        env,
        permissions,
    )
}

fn tasks_command(parsed: tasks_cli::ParsedTasks) -> Command {
    match parsed {
        tasks_cli::ParsedTasks::Help => Command::TasksHelp,
        tasks_cli::ParsedTasks::List { config } => Command::TasksList { config },
        tasks_cli::ParsedTasks::Run {
            name,
            args,
            config,
            env,
        } => Command::TasksRun {
            from_subcommand: true,
            name,
            args,
            config,
            env,
        },
    }
}

/// Classifies a positional token as a file or a task shorthand.
///
/// Reserved words, `--`, help, version, and eval are handled before this.
/// A syntactic file or an existing regular file never consults tasks. A
/// directory does not steal a task. `--no-config` skips task lookup.
#[allow(clippy::too_many_arguments)]
fn finish_positional(
    first: &OsString,
    rest: &[OsString],
    allow_remote: AllowRemote,
    config: ConfigChoice,
    npm: NpmFlags,
    node_compat: bool,
    node_globals: NodeGlobals,
    env: Vec<(String, String)>,
    permissions: CliPermissions,
) -> Result<Command, String> {
    reject_node_globals_conflict(node_globals, node_compat)?;
    let too_many = || format!("expected one input file, got {}", rest.len());
    let Some(text) = first.to_str() else {
        return Ok(file_command(
            (first, &rest[1..]),
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            permissions,
        ));
    };
    if text.starts_with('-') {
        if rest.len() > 1 {
            return Err(too_many());
        }
        return Err(format!("unknown option `{text}`"));
    }
    if is_syntactic_file(text, first) || is_regular_file(first) {
        return Ok(file_command(
            (first, &rest[1..]),
            allow_remote,
            config,
            npm,
            node_compat,
            node_globals,
            env,
            permissions,
        ));
    }
    if !matches!(config, ConfigChoice::Disabled) && tasks_cli::task_defined(text, &config)? {
        permissions.reject_on("tasks")?;
        tasks_cli::reject_task_runtime_flags(allow_remote, npm, node_compat, node_globals)?;
        let args = tasks_cli::forward_task_args(&rest[1..])?;
        return Ok(Command::TasksRun {
            from_subcommand: false,
            name: text.to_owned(),
            args,
            config,
            env,
        });
    }
    Ok(file_command(
        (first, &rest[1..]),
        allow_remote,
        config,
        npm,
        node_compat,
        node_globals,
        env,
        permissions,
    ))
}

#[allow(clippy::too_many_arguments)]
fn file_command(
    (input, script_args): (&OsString, &[OsString]),
    allow_remote: AllowRemote,
    config: ConfigChoice,
    npm: NpmFlags,
    node_compat: bool,
    node_globals: NodeGlobals,
    env: Vec<(String, String)>,
    permissions: CliPermissions,
) -> Command {
    Command::Run {
        local_cjs_root: None,
        input: classify_input(input),
        script_args: script_args.to_vec(),
        allow_remote,
        config,
        npm,
        node_compat,
        node_globals,
        env,
        permissions,
    }
}

fn is_syntactic_file(text: &str, raw: &OsString) -> bool {
    if matches!(classify_input(raw), Input::Url(_)) {
        return true;
    }
    text.contains('/')
        || text.contains('\\')
        || text.starts_with('.')
        || text.ends_with(".js")
        || text.ends_with(".mjs")
        || text.ends_with(".vjs")
        || text.ends_with(".ts")
        || text.ends_with(".mts")
        || text.ends_with(".vts")
}

fn is_regular_file(token: &OsStr) -> bool {
    std::fs::metadata(token).is_ok_and(|meta| meta.is_file())
}

/// Parses `vjs test <file-or-glob>...`.
///
/// Every argument is a pattern. `--allow-remote`, `--no-allow-remote`,
/// `--no-npm`, `--frozen-lockfile`, `--offline`, `--no-node-compat`,
/// `--node-globals`, `--no-node-globals`, `--config <path>`, and `--no-config`
/// may appear before or after `test` and
/// apply to each selected file's fresh runtime. `--` ends option parsing so a
/// pattern beginning with `-`, including one named `--allow-remote`, can still
/// be named. The command requires at least one pattern; discovery defaults are
/// deliberately absent.
#[allow(clippy::too_many_arguments)]
fn parse_test_args(
    args: &[OsString],
    mut allow_remote: AllowRemote,
    mut config: ConfigChoice,
    #[cfg_attr(not(feature = "npm"), allow(unused_mut))] mut npm: NpmFlags,
    mut node_compat: bool,
    mut node_globals: NodeGlobals,
    env: Vec<(String, String)>,
    mut permissions: CliPermissions,
) -> Result<Command, String> {
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        return Ok(Command::Help);
    }
    let mut patterns = Vec::new();
    let mut filter: Option<String> = None;
    let mut after_double_dash = false;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if !after_double_dash && arg == "--allow-native" {
            allow_native_flag(&mut npm)?;
            index += 1;
            continue;
        }
        if !after_double_dash
            && arg
                .to_str()
                .is_some_and(|flag| flag.starts_with("--allow-native="))
        {
            record_permission_flag(arg.to_str().unwrap_or_default(), &mut permissions)?;
            allow_native_flag(&mut npm)?;
            index += 1;
            continue;
        }
        if !after_double_dash && arg.to_str().is_some_and(is_permission_flag) {
            record_permission_flag(arg.to_str().unwrap_or_default(), &mut permissions)?;
            index += 1;
            continue;
        }
        if !after_double_dash && add_install_cli::is_lifecycle_switch(arg) {
            return Err(add_install_cli::LIFECYCLE_POSITION.to_owned());
        }
        let Some(value) = arg.to_str() else {
            return Err("test file or glob names must be valid UTF-8".to_string());
        };
        if !after_double_dash && value == "--" {
            after_double_dash = true;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--allow-remote" {
            allow_remote.choose(AllowRemote::Enabled)?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-allow-remote" {
            allow_remote.choose(AllowRemote::Disabled)?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--node-globals" {
            node_globals.choose(NodeGlobals::Enabled)?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-node-globals" {
            node_globals.choose(NodeGlobals::Disabled)?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-npm-cjs" {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--no-npm-cjs` requires `vaeljs` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.npm_cjs = false;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--no-npm" {
            #[cfg(not(feature = "npm"))]
            return Err("`--no-npm` requires `vaeljs` built with the `npm` feature".to_string());
            #[cfg(feature = "npm")]
            {
                npm.enabled = false;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--frozen-lockfile" {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--frozen-lockfile` requires `vaeljs` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.frozen_lockfile = true;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--no-peer" {
            #[cfg(not(feature = "npm"))]
            return Err("`--no-peer` requires `vaeljs` built with the `npm` feature".to_string());
            #[cfg(feature = "npm")]
            {
                npm.auto_install_peers = false;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--offline" {
            #[cfg(not(feature = "npm"))]
            return Err("`--offline` requires `vaeljs` built with the `npm` feature".to_string());
            #[cfg(feature = "npm")]
            {
                npm.offline = true;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--no-node-compat" {
            node_compat = false;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-config" {
            config.set_disabled()?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--config" {
            let path = args
                .get(index + 1)
                .ok_or_else(|| "`--config` requires a path".to_string())?;
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 2;
            continue;
        }
        if !after_double_dash && let Some(path) = value.strip_prefix("--config=") {
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 1;
            continue;
        }
        if !after_double_dash && (value == "--filter" || value.starts_with("--filter=")) {
            if filter.is_some() {
                return Err("`--filter` may only be given once".to_string());
            }
            let selected = if let Some(rest) = value.strip_prefix("--filter=") {
                rest.to_string()
            } else {
                let Some(next) = args.get(index + 1) else {
                    return Err("`--filter` requires a substring".to_string());
                };
                let Some(next) = next.to_str() else {
                    return Err("`--filter` value must be valid UTF-8".to_string());
                };
                index += 1;
                next.to_string()
            };
            filter = Some(selected);
            index += 1;
            continue;
        }
        if !after_double_dash && value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        patterns.push(value.to_string());
        index += 1;
    }
    if patterns.is_empty() {
        return Err("no test files or globs given".to_string());
    }
    reject_node_globals_conflict(node_globals, node_compat)?;
    Ok(Command::Test {
        patterns,
        filter,
        allow_remote,
        config,
        npm,
        node_compat,
        node_globals,
        env,
        permissions,
    })
}

/// Parses `vjs types [--profile <v8|lite>] [--out-dir <dir>]`.
fn parse_types_args(args: &[OsString]) -> Result<Command, String> {
    reject_lifecycle_options(args)?;
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        return Ok(Command::TypesHelp);
    }

    let mut profile: Option<Profile> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`types` options must be valid UTF-8".to_string());
        };
        if value == "--profile" {
            if profile.is_some() {
                return Err("`--profile` cannot be specified more than once".to_string());
            }
            let raw = args
                .get(index + 1)
                .ok_or_else(|| "`--profile` requires a value (`v8` or `lite`)".to_string())?;
            let text = raw
                .to_str()
                .ok_or_else(|| "`--profile` must be valid UTF-8".to_string())?;
            profile = Some(parse_profile(text)?);
            index += 2;
            continue;
        }
        if let Some(text) = value.strip_prefix("--profile=") {
            if profile.is_some() {
                return Err("`--profile` cannot be specified more than once".to_string());
            }
            profile = Some(parse_profile(text)?);
            index += 1;
            continue;
        }
        if value == "--out-dir" {
            if out_dir.is_some() {
                return Err("`--out-dir` cannot be specified more than once".to_string());
            }
            let dir = args
                .get(index + 1)
                .ok_or_else(|| "`--out-dir` requires a directory".to_string())?;
            if dir.is_empty() {
                return Err("`--out-dir` requires a non-empty directory".to_string());
            }
            out_dir = Some(PathBuf::from(dir));
            index += 2;
            continue;
        }
        if let Some(dir) = value.strip_prefix("--out-dir=") {
            if out_dir.is_some() {
                return Err("`--out-dir` cannot be specified more than once".to_string());
            }
            if dir.is_empty() {
                return Err("`--out-dir` requires a non-empty directory".to_string());
            }
            out_dir = Some(PathBuf::from(dir));
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    Ok(Command::Types {
        profile: profile.unwrap_or(Profile::V8),
        out_dir,
    })
}

// Only for commands without forwarded arguments. Check before an option
// parser can echo an unknown switch (including as a missing option's value).
fn reject_lifecycle_options(args: &[OsString]) -> Result<(), String> {
    if args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| add_install_cli::is_lifecycle_switch(arg))
    {
        return Err(add_install_cli::LIFECYCLE_POSITION.to_owned());
    }
    Ok(())
}

/// Parses `vjs lsp [--stdio] [--profile <v8|lite>] [--project <dir>] [--config <path> | --no-config] [--no-node-compat]`.
fn parse_lsp_args(
    args: &[OsString],
    mut config: ConfigChoice,
    mut node_compat: bool,
    env: Vec<(String, String)>,
) -> Result<Command, String> {
    reject_lifecycle_options(args)?;
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        return Ok(Command::LspHelp);
    }

    let mut stdio_seen = false;
    let mut parse_worker_seen = false;
    let mut profile: Option<Profile> = None;
    let mut project: Option<PathBuf> = None;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("`lsp` options must be valid UTF-8".to_string());
        };
        if value == "--parse-worker" {
            if parse_worker_seen {
                return Err("`--parse-worker` cannot be specified more than once".to_string());
            }
            parse_worker_seen = true;
            index += 1;
            continue;
        }
        if value == "--stdio" {
            if stdio_seen {
                return Err("`--stdio` cannot be specified more than once".to_string());
            }
            stdio_seen = true;
            index += 1;
            continue;
        }
        if value == "--no-node-compat" {
            node_compat = false;
            index += 1;
            continue;
        }
        if value == "--no-config" {
            config.set_disabled()?;
            index += 1;
            continue;
        }
        if value == "--config" {
            let path = args
                .get(index + 1)
                .ok_or_else(|| "`--config` requires a path".to_string())?;
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 2;
            continue;
        }
        if let Some(path) = value.strip_prefix("--config=") {
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 1;
            continue;
        }
        if value == "--profile" {
            if profile.is_some() {
                return Err("`--profile` cannot be specified more than once".to_string());
            }
            let raw = args
                .get(index + 1)
                .ok_or_else(|| "`--profile` requires a value (`v8` or `lite`)".to_string())?;
            let text = raw
                .to_str()
                .ok_or_else(|| "`--profile` must be valid UTF-8".to_string())?;
            profile = Some(parse_profile(text)?);
            index += 2;
            continue;
        }
        if let Some(text) = value.strip_prefix("--profile=") {
            if profile.is_some() {
                return Err("`--profile` cannot be specified more than once".to_string());
            }
            profile = Some(parse_profile(text)?);
            index += 1;
            continue;
        }
        if value == "--project" {
            if project.is_some() {
                return Err("`--project` cannot be specified more than once".to_string());
            }
            let dir = args
                .get(index + 1)
                .ok_or_else(|| "`--project` requires a directory".to_string())?;
            if dir.is_empty() {
                return Err("`--project` requires a non-empty directory".to_string());
            }
            project = Some(PathBuf::from(dir));
            index += 2;
            continue;
        }
        if let Some(dir) = value.strip_prefix("--project=") {
            if project.is_some() {
                return Err("`--project` cannot be specified more than once".to_string());
            }
            if dir.is_empty() {
                return Err("`--project` requires a non-empty directory".to_string());
            }
            project = Some(PathBuf::from(dir));
            index += 1;
            continue;
        }
        if value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    if parse_worker_seen {
        if config != ConfigChoice::Auto
            || !node_compat
            || stdio_seen
            || profile.is_some()
            || project.is_some()
        {
            return Err("`--parse-worker` cannot be combined with other `lsp` options".to_string());
        }
        return Ok(Command::LspParseWorker { env });
    }

    Ok(Command::Lsp {
        profile: profile.unwrap_or(Profile::V8),
        node_compat,
        config,
        project,
        env,
    })
}

fn parse_profile(value: &str) -> Result<Profile, String> {
    match value {
        "v8" => Ok(Profile::V8),
        "lite" => Ok(Profile::Lite),
        _ => Err(format!(
            "invalid profile `{value}`: expected `v8` or `lite`"
        )),
    }
}

/// Decides whether an input names a local path or a remote URL.
///
/// `http:`, `https:`, `gh:`, and `github:` are treated as URLs. A Windows drive
/// path such as `C:\work\main.js` parses as a one-letter URL scheme, and every
/// other string is a path, so the existing path handling is unchanged. A `gh:`
/// or `github:` input still fails unless remote loading is enabled; the runtime
/// performs the grammar check and the opt-in check.
fn classify_input(input: &OsString) -> Input {
    if let Some(text) = input.to_str() {
        let https = text
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"));
        let http = text
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"));
        let github = text
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("gh:"))
            || text
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("github:"));
        if https || http || github {
            return Input::Url(text.to_string());
        }
    }
    Input::Path(PathBuf::from(input))
}

/// Rejects `--config` names other than `vael.jsonc` and `vael.json`.
///
/// The path is not included in the error. `package.json` stays legal only for
/// `add` and `install`.
pub(crate) fn require_manifest_file_name(path: &Path) -> Result<(), String> {
    let name = path.file_name().and_then(|name| name.to_str());
    if name.is_some_and(|name| MANIFEST_FILE_NAMES.contains(&name)) {
        Ok(())
    } else {
        Err("`--config` must name vael.jsonc or vael.json".to_string())
    }
}

fn load_config(
    choice: &ConfigChoice,
    skip_permissions: bool,
) -> Result<Option<LoadedConfig>, String> {
    match choice {
        ConfigChoice::Disabled => Ok(Some(LoadedConfig::disabled())),
        ConfigChoice::Explicit(path) => {
            require_manifest_file_name(path)?;
            LoadedConfig::load_with_options(path, skip_permissions)
                .map(Some)
                .map_err(|err| format!("cannot load manifest: {err}"))
        }
        ConfigChoice::Auto => Ok(None),
    }
}

fn config_for_entry(
    loaded: Option<&LoadedConfig>,
    discovery: &mut EntryDiscovery,
    entry: Option<&Path>,
    eval: bool,
    skip_permissions: bool,
) -> Result<EntryConfig, String> {
    let result = if let Some(path) = entry {
        let path =
            std::path::absolute(path).map_err(|err| format!("cannot resolve entry: {err}"))?;
        let Some(directory) = path.parent() else {
            return Ok(EntryConfig::default());
        };
        let location = if eval { directory } else { &path };
        match loaded {
            Some(config) => config.for_entry_with_options(Some(location), skip_permissions),
            None => discovery.for_entry_with_options(directory, location, skip_permissions),
        }
    } else {
        loaded.map_or_else(
            || Ok(EntryConfig::default()),
            |config| config.for_entry_with_options(None, skip_permissions),
        )
    };
    result.map_err(|err| format!("cannot load manifest configuration: {err}"))
}

#[allow(clippy::too_many_arguments)]
fn run(
    prog_name: &str,
    (input, script_args): (Input, Vec<OsString>),
    allow_remote: bool,
    config: &ConfigChoice,
    npm: NpmFlags,
    compat: CompatInputs,
    local_cjs_root: Option<PathBuf>,
    permissions: CliPermissions,
) -> ExitCode {
    if matches!(&input, Input::Path(path) if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("node")))
    {
        let message = if !cfg!(feature = "native-addons") {
            "ERR_NATIVE_NOT_BUILT: vjs was built without native-addons"
        } else if !npm.allow_native {
            "ERR_NATIVE_DENIED: native addons require --allow-native"
        } else {
            "ERR_NATIVE_FORMAT: a .node file is not a script; load it from trusted code"
        };
        return startup_failure(prog_name, message);
    }
    let skip_manifest_permissions = permissions.only_explicit
        || matches!(config, ConfigChoice::Disabled)
        || matches!(input, Input::Url(_));
    let loaded = match load_config(config, skip_manifest_permissions) {
        Ok(loaded) => loaded,
        Err(message) => {
            eprintln!("{prog_name}: {message}");
            return ExitCode::from(EXIT_STARTUP_FAILURE);
        }
    };
    let eval_path = matches!(input, Input::Eval(_)).then(eval_source_path);
    let entry = match &input {
        Input::Path(path) => Some(path.as_path()),
        Input::Url(_) => None,
        Input::Eval(_) => eval_path.as_deref(),
    };
    let (entry, effective, manifest_permissions) = match config_for_entry(
        loaded.as_ref(),
        &mut EntryDiscovery::default(),
        entry,
        eval_path.is_some(),
        skip_manifest_permissions,
    )
    .and_then(|entry| {
        Ok((
            entry.resolver,
            compat.resolve(entry.compat)?,
            entry.permissions,
        ))
    }) {
        Ok(settings) => settings,
        Err(message) => return startup_failure(prog_name, &message),
    };

    let permissions_engine = match resolve_cli_permissions(
        &permissions,
        manifest_permissions,
        matches!(input, Input::Url(_)),
    ) {
        Ok(engine) => engine,
        Err(message) => return startup_failure(prog_name, &message),
    };
    let mut options = RuntimeOptions::new()
        .with_script_argv(script_argv(&input, script_args))
        .with_permissions_arc(permissions_engine);
    if let Some(root) = local_cjs_root {
        if !effective.node_compat
            || !cfg!(all(feature = "node-compat", not(target_arch = "wasm32")))
        {
            return startup_failure(
                prog_name,
                "`--local-cjs-root` requires enabled Node compatibility",
            );
        }
        let Ok(root) = root.canonicalize() else {
            return startup_failure(
                prog_name,
                "`--local-cjs-root` requires an existing directory",
            );
        };
        if !root.is_dir() {
            return startup_failure(
                prog_name,
                "`--local-cjs-root` requires an existing directory",
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            options = options.with_local_cjs_root(root);
        }
    }
    if matches!(input, Input::Path(_)) {
        options = options.with_stdin_from_stdin();
    }
    let mut runtime = match create_runtime(
        allow_remote,
        entry,
        npm,
        effective,
        !matches!(config, ConfigChoice::Disabled),
        options,
    ) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("{prog_name}: {error}");
            return ExitCode::from(EXIT_STARTUP_FAILURE);
        }
    };

    let result = match &input {
        Input::Path(path) => runtime.run_file(path),
        Input::Url(url) => runtime.run_url(url),
        Input::Eval(code) => {
            let eval_path = eval_path.unwrap_or_else(eval_source_path);
            let Some(name) = eval_path.to_str() else {
                eprintln!("{prog_name}: eval module name must be valid UTF-8");
                return ExitCode::from(EXIT_STARTUP_FAILURE);
            };
            runtime.run_source(name, code)
        }
    };
    match result {
        Ok(()) => match runtime.exit_code() {
            Some(code) => ExitCode::from((code & 0xff) as u8),
            None => ExitCode::SUCCESS,
        },
        Err(error) => {
            eprintln!("{prog_name}: {error}");
            ExitCode::from(exit_code(&error))
        }
    }
}

/// Creates a runtime, with remote and JSR loading only when explicitly enabled,
/// an optional `vael.jsonc` [`ImportResolver`], npm policy flags, and optional
/// `node:*` compat.
///
/// Each call gets its own default [`RemoteOptions`], so a fresh runtime also
/// gets a fresh remote request, module, and byte budget. The default package
/// cache is shared per user profile, as for a normal run. The JSR loader uses
/// the same client, limits, and cache for `jsr:` metadata and files.
fn create_runtime(
    allow_remote: bool,
    import_resolver: Option<ImportResolver>,
    npm: NpmFlags,
    compat: EffectiveCompat,
    discover_project_config: bool,
    options: RuntimeOptions,
) -> Result<Runtime, Error> {
    if npm.allow_native && (allow_remote || !compat.node_compat) {
        return Err(Error::NativeBuiltins(
            "ERR_NATIVE_DENIED: --allow-native requires local-only loading and Node compatibility"
                .to_owned(),
        ));
    }
    let mut options = options
        .with_node_compat(compat.node_compat)
        .with_node_globals(compat.node_globals)
        .with_allow_native(npm.allow_native);
    // `--allow-native` is confined to the working directory unless the user
    // supplied an explicit `--local-cjs-root`. This also applies when npm CJS
    // is disabled so `process.dlopen` cannot escape the grant.
    #[cfg(not(target_arch = "wasm32"))]
    if npm.allow_native {
        options = options.with_local_cjs_root_if_unset(".");
    }
    if allow_remote {
        options = options.with_remote(RemoteOptions::new());
    }
    if let Some(resolver) = import_resolver {
        options = options.with_import_resolver(resolver);
    }
    #[cfg(feature = "npm")]
    {
        let npm_options = NpmOptions::new()
            .with_enabled(npm.enabled)
            .with_frozen_lockfile(npm.frozen_lockfile)
            .with_auto_install_peers(npm.auto_install_peers)
            .with_offline(npm.offline)
            .with_discover_project_npmrc(discover_project_config)
            .with_discover_workspace_lock(discover_project_config);
        options = options.with_npm(npm_options).with_npm_cjs(compat.npm_cjs);
    }
    #[cfg(not(feature = "npm"))]
    let _ = (npm, discover_project_config);
    Runtime::with_options(options)
}

fn allow_native_flag(flags: &mut NpmFlags) -> Result<(), String> {
    if !cfg!(feature = "native-addons") {
        return Err("ERR_NATIVE_NOT_BUILT: vjs was built without native-addons".to_owned());
    }
    flags.allow_native = true;
    Ok(())
}

fn script_argv(input: &Input, script_args: Vec<OsString>) -> Vec<String> {
    let exe = std::env::current_exe().map_or_else(
        |_| DEFAULT_PROG_NAME.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    let entry = match input {
        Input::Path(path) => std::path::absolute(path)
            .unwrap_or_else(|_| path.clone())
            .to_string_lossy()
            .into_owned(),
        Input::Url(url) => url.to_string(),
        Input::Eval(_) => "[eval]".to_owned(),
    };
    [exe, entry]
        .into_iter()
        .chain(
            script_args
                .into_iter()
                .map(|arg| arg.to_string_lossy().into_owned()),
        )
        .collect()
}

fn exit_code(error: &Error) -> u8 {
    match error {
        Error::Core(_)
        | Error::TypeScript { .. }
        | Error::RemoteTypeScript { .. }
        | Error::TestRunner(_) => EXIT_RUNTIME_FAILURE,
        _ => EXIT_STARTUP_FAILURE,
    }
}

/// Cumulative counters printed after every selected test file has run.
#[derive(Default)]
struct TestTotals {
    files: usize,
    total: u32,
    passed: u32,
    failed: u32,
    pending: u32,
    skipped: u32,
    unhandled: u32,
    unsettled: u32,
}

impl TestTotals {
    fn add(&mut self, report: &TestReport) {
        self.files += 1;
        self.total += report.total;
        self.passed += report.passed;
        self.failed += report.failed;
        self.pending += report.pending;
        self.skipped += report.skipped;
        self.unhandled += report.unhandled;
        self.unsettled += report.unsettled;
    }

    fn all_passed(&self) -> bool {
        self.failed == 0 && self.pending == 0 && self.unhandled == 0 && self.unsettled == 0
    }
}

/// Expands the arguments, then runs each file in a fresh runtime.
///
/// A file that fails to load, fails a test, registers no tests, leaves a test
/// pending, or leaves an unhandled rejection makes the command exit 1. A later
/// file still runs, and each file gets a new isolate so globals, module state,
/// and the test queue cannot leak between files. With `allow_remote`, every
/// fresh runtime can also load `https:` modules, with its own default remote
/// limits and the shared user-profile package cache.
#[allow(clippy::too_many_arguments)]
fn run_tests(
    prog_name: &str,
    patterns: &[String],
    filter: Option<&str>,
    allow_remote: bool,
    config: &ConfigChoice,
    npm: NpmFlags,
    compat: CompatInputs,
    permissions: CliPermissions,
) -> ExitCode {
    let skip_manifest_permissions =
        permissions.only_explicit || matches!(config, ConfigChoice::Disabled);
    let loaded = match load_config(config, skip_manifest_permissions) {
        Ok(loaded) => loaded,
        Err(message) => {
            eprintln!("{prog_name}: {message}");
            return ExitCode::from(EXIT_STARTUP_FAILURE);
        }
    };

    let files = match vaeljs_module_policy::test_glob::expand(patterns) {
        Ok(files) => files,
        Err(message) => return startup_failure(prog_name, &message),
    };

    let mut settings = Vec::with_capacity(files.len());
    let mut discovery = EntryDiscovery::default();
    for file in &files {
        let resolved = config_for_entry(
            loaded.as_ref(),
            &mut discovery,
            Some(file),
            false,
            skip_manifest_permissions,
        )
        .and_then(|entry| {
            Ok((
                entry.resolver,
                compat.resolve(entry.compat)?,
                entry.permissions,
            ))
        });
        match resolved {
            Ok(resolved) => settings.push(resolved),
            Err(message) => return startup_failure(prog_name, &message),
        }
    }

    let mut totals = TestTotals::default();
    let mut failed_files = 0usize;
    for (file, (resolver, effective, manifest_permissions)) in files.iter().zip(settings) {
        println!("test {}:", file.display());
        let permissions_engine =
            match resolve_cli_permissions(&permissions, manifest_permissions, false) {
                Ok(engine) => engine,
                Err(message) => return startup_failure(prog_name, &message),
            };
        let runtime_options = match filter {
            Some(selected) => RuntimeOptions::new()
                .with_test_filter(selected.to_owned())
                .with_permissions_arc(permissions_engine),
            None => RuntimeOptions::new().with_permissions_arc(permissions_engine),
        };
        let mut runtime = match create_runtime(
            allow_remote,
            resolver,
            npm,
            effective,
            !matches!(config, ConfigChoice::Disabled),
            runtime_options,
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("{prog_name}: {error}");
                return ExitCode::from(EXIT_STARTUP_FAILURE);
            }
        };
        runtime.use_node_test_harness();
        if let Err(error) = runtime.run_file(file) {
            eprintln!("{prog_name}: {}: {error}", file.display());
            failed_files += 1;
            continue;
        }
        if let Some(code) = runtime.exit_code()
            && code != 0
        {
            eprintln!("{prog_name}: {}: exited with code {code}", file.display());
            failed_files += 1;
            continue;
        }
        match runtime.run_tests() {
            Ok(report) => {
                let no_tests = report.total == 0 && report.unhandled == 0;
                let all_skipped = report.total > 0
                    && report.passed == 0
                    && report.failed == 0
                    && report.pending == 0
                    && report.skipped > 0;
                totals.add(&report);
                if no_tests {
                    eprintln!("{prog_name}: {}: no tests registered", file.display());
                    failed_files += 1;
                } else if all_skipped {
                    eprintln!(
                        "{prog_name}: {}: no tests ran (all {} were skipped or filtered)",
                        file.display(),
                        report.skipped
                    );
                    failed_files += 1;
                } else if !report.all_passed() {
                    failed_files += 1;
                }
            }
            Err(error) => {
                eprintln!("{prog_name}: {}: {error}", file.display());
                failed_files += 1;
            }
        }
    }

    if totals.files != files.len() {
        println!("# {} file(s) executed", totals.files);
    }
    let skipped = if totals.skipped == 0 {
        String::new()
    } else {
        format!(", {} skipped", totals.skipped)
    };
    println!(
        "# {} selected file(s): {} test(s): {} passed, {} failed, {} pending{skipped}, {} unhandled, {} unsettled; {} file(s) failed",
        files.len(),
        totals.total,
        totals.passed,
        totals.failed,
        totals.pending,
        totals.unhandled,
        totals.unsettled,
        failed_files
    );
    if failed_files > 0 || !totals.all_passed() {
        ExitCode::from(EXIT_RUNTIME_FAILURE)
    } else {
        ExitCode::SUCCESS
    }
}

fn run_types(prog_name: &str, profile: Profile, out_dir: Option<&Path>) -> ExitCode {
    match out_dir {
        Some(dir) => match vaeljs_dts::write_types_dir(profile, dir) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!(
                    "{prog_name}: cannot write types to `{}`: {error}",
                    dir.display()
                );
                ExitCode::from(EXIT_STARTUP_FAILURE)
            }
        },
        None => {
            use std::io::{ErrorKind, Write};
            let bundle = vaeljs_dts::render_bundle(profile);
            let mut stdout = std::io::stdout().lock();
            match stdout
                .write_all(bundle.as_bytes())
                .and_then(|()| stdout.flush())
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("{prog_name}: cannot write types to stdout: {error}");
                    ExitCode::from(EXIT_STARTUP_FAILURE)
                }
            }
        }
    }
}

fn run_lsp(
    prog_name: &str,
    profile: Profile,
    node_compat: bool,
    config: &ConfigChoice,
    project: Option<&Path>,
) -> ExitCode {
    if let Some(dir) = project
        && !dir.is_dir()
    {
        eprintln!(
            "{prog_name}: `--project` directory `{}` does not exist",
            dir.display()
        );
        return ExitCode::from(EXIT_STARTUP_FAILURE);
    }
    let (no_config, config_path) = match config {
        ConfigChoice::Auto => (false, None),
        ConfigChoice::Disabled => (true, None),
        ConfigChoice::Explicit(path) => {
            if let Err(err) = Manifest::from_path(path) {
                eprintln!(
                    "{prog_name}: cannot load manifest `{}`: {err}",
                    path.display()
                );
                return ExitCode::from(EXIT_STARTUP_FAILURE);
            }
            (false, Some(path.clone()))
        }
    };
    let current_exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{prog_name}: lsp error: failed to locate current executable: {error}");
            return ExitCode::from(EXIT_RUNTIME_FAILURE);
        }
    };
    let options = vaeljs_lsp::LspOptions {
        profile,
        node_compat,
        no_config,
        config_path,
        project_root: project.map(Path::to_path_buf),
        parse_worker: Some(vaeljs_lsp::ParseWorkerCommand {
            program: current_exe,
            args: vec!["lsp".to_owned(), "--parse-worker".to_owned()],
        }),
    };
    match vaeljs_lsp::run_stdio_with_options(options) {
        Ok(outcome) if outcome.clean_exit => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(EXIT_RUNTIME_FAILURE),
        Err(error) => {
            eprintln!("{prog_name}: lsp error: {error}");
            ExitCode::from(EXIT_RUNTIME_FAILURE)
        }
    }
}

fn run_lsp_parse_worker(prog_name: &str) -> ExitCode {
    match vaeljs_lsp::run_parse_worker_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{prog_name}: lsp parse-worker error: {error}");
            ExitCode::from(EXIT_RUNTIME_FAILURE)
        }
    }
}

fn lsp_help(prog_name: &str) -> String {
    format!(
        "\
vaeljs {}
Start the Language Server Protocol (LSP) server over standard I/O.

Usage:
  {prog_name} lsp [options]

Options:
  --stdio              communicate over stdin/stdout (default)
  --profile <v8|lite>  runtime profile (`v8` or `lite`, default `v8`)
  --project <dir>      explicit project/workspace root directory
  --config <path>      use an explicit vael.jsonc manifest instead of discovery
  --no-config          disable vael.jsonc manifest discovery
  --no-node-compat     disable built-in `node:*` compatibility modules
  -h, --help           show this help

Docs: https://vaeljs.com/cli/commands/
",
        env!("CARGO_PKG_VERSION")
    )
}

fn types_help(prog_name: &str) -> String {
    format!(
        "\
vaeljs {}
Emit TypeScript declarations (.d.ts) for VaelJS globals and `vael:*` built-in modules.

Usage:
  {prog_name} types [options]

Options:
  --profile <v8|lite>  runtime profile to emit (`v8` or `lite`, default `v8`)
  --out-dir <dir>      write the types/ directory layout instead of stdout
  -h, --help           show this help

Examples:
  {prog_name} types > vjs.d.ts
  {prog_name} types --profile lite > vjs-lite.d.ts
  {prog_name} types --out-dir ./types

Docs: https://vaeljs.com/cli/commands/
",
        env!("CARGO_PKG_VERSION")
    )
}

/// The default `--help` text, shared by `<prog_name> --help` and `<prog_name> test --help`.
///
/// Kept to one screen. Module lists and remote limits live at the docs URL.
/// Every option named here is one the parser accepts. The `-e` example uses
/// `vael:os/env` only when that feature is enabled; otherwise it is a plain
/// `console.log` so the sample still runs.
fn help(prog_name: &str) -> String {
    // `concat!` keeps the leading spaces. A `\` line continuation would drop them.
    #[cfg(feature = "npm")]
    let remote_options = concat!(
        "  --allow-remote       allow https:, gh:, github:, jsr:, and npm: fetches\n",
        "  --no-allow-remote    force remote loading off, overriding VAELJS_ALLOW_REMOTE\n",
        "  --no-npm             disable npm: and package.json module resolution\n",
        "  --no-npm-cjs         keep npm: ESM loading but reject CommonJS package files\n",
        "  --frozen-lockfile    refuse npm resolutions not pinned in vael.lock\n",
        "  --no-peer            do not auto-install missing peer dependencies\n",
        "  --offline            refuse network fetches; serve npm packages from the cache\n",
    );
    // Only a build that can actually load `.node` files advertises the flag.
    #[cfg(feature = "native-addons")]
    let allow_native_line = "  --allow-native       authorize trusted local .node code\n";
    #[cfg(not(feature = "native-addons"))]
    let allow_native_line = "";
    #[cfg(not(feature = "npm"))]
    let remote_options = concat!(
        "  --allow-remote       allow https:, gh:, github:, and jsr: loads\n",
        "  --no-allow-remote    force remote loading off, overriding VAELJS_ALLOW_REMOTE\n",
    );

    #[cfg(feature = "vael-db")]
    let db_line = "  db migrate <subcommand> — manage SQL migrations\n";
    #[cfg(not(feature = "vael-db"))]
    let db_line = "";

    #[cfg(feature = "npm")]
    let add_install_lines = concat!(
        "  add <specifier>... — add a package and update vael.lock\n",
        "  install — cache declared dependencies (does not prune)\n",
    );
    #[cfg(not(feature = "npm"))]
    let add_install_lines = "";

    // The eval example must be runnable on this build. `vael:os/env` is absent when
    // that feature is disabled.
    #[cfg(feature = "vael-env")]
    let eval_example = format!(
        "{prog_name} MY_VAR=test -e \"import {{ get }} from 'vael:os/env'; console.log(get('MY_VAR'));\""
    );
    #[cfg(not(feature = "vael-env"))]
    let eval_example = format!("{prog_name} -e \"console.log(1 + 1);\"");

    format!(
        "\
vaeljs {version}
Run an ECMAScript module, erasable TypeScript, or inline code.
Usage:
  {prog_name} [KEY=VALUE...] [options] <file|url> [args...]
  {prog_name} [KEY=VALUE...] [options] -e <code> [-- args...]
  {prog_name} [KEY=VALUE...] <subcommand> [options]

Subcommands:
{add_install_lines}  test <file-or-glob>... — run test files
  types [--profile <v8|lite>] [--out-dir <dir>] — emit .d.ts declarations
  tasks [name] [args...] — list or run project tasks
  repl [options] — interactive shell (also with no arguments on a terminal)
  lsp [--stdio] — start the Language Server Protocol server
{db_line}
Options:
  -e, --eval <code>    evaluate code instead of a file
{remote_options}{allow_native_line}  --only-explicit/--allow-<domain>/--deny-<domain>  permission flags (e.g. --allow-env=read@glob:APP_*)
  --allow-all/--deny-all  grant/deny every permission domain
  --no-node-compat     disable built-in node:* compatibility modules
  --local-cjs-root <dir>  grant confined createRequire() to local scripts (run only)
  --node-globals       install Node.js globals on globalThis (default: off)
  --no-node-globals    force Node.js globals off, overriding VAELJS_NODE_GLOBALS
  --config <path>      use an explicit vael.jsonc or vael.json
  --no-config          disable vael.jsonc/vael.json discovery (manifest compat is per-entry)
  -h, --help           show this help
  -V, --version        show the version
  --                   end option parsing
Examples:
  {prog_name} ./app.vts
  {prog_name} MY_VAR=test ./script.vjs
  {eval_example}
  {prog_name} test \"tests/**/*.test.vts\"
  {prog_name} types --out-dir ./types

Docs: https://vaeljs.com/cli/commands/
",
        version = env!("CARGO_PKG_VERSION"),
    )
}

#[cfg(test)]
mod tests {
    use super::ALLOW_REMOTE_ENV;
    use super::AllowRemote;
    use super::CliPermissions;
    use super::Command;
    use super::ConfigChoice;
    use super::DEFAULT_PROG_NAME;
    use super::NodeGlobals;
    use super::NpmFlags;
    use super::parse_args;
    use super::parse_boolean_env;
    use super::program_name_from_arg0;
    use std::ffi::OsStr;
    use std::ffi::OsString;
    use std::path::PathBuf;
    use vaeljs_dts::Profile;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn test_command_carries_allow_remote_from_before_the_subcommand() {
        assert_eq!(
            parse_args(args(&["--allow-remote", "test", "a.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string()],
                allow_remote: AllowRemote::Enabled,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn test_command_carries_allow_remote_from_after_the_subcommand() {
        assert_eq!(
            parse_args(args(&["test", "--allow-remote", "a.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string()],
                allow_remote: AllowRemote::Enabled,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn test_command_carries_no_allow_remote_from_either_side() {
        for values in [
            ["--no-allow-remote", "test", "a.test.js"].as_slice(),
            ["test", "--no-allow-remote", "a.test.js"].as_slice(),
        ] {
            assert_eq!(
                parse_args(args(values)),
                Ok(Command::Test {
                    permissions: CliPermissions::default(),
                    filter: None,
                    patterns: vec!["a.test.js".to_string()],
                    allow_remote: AllowRemote::Disabled,
                    config: ConfigChoice::Auto,
                    npm: NpmFlags::default(),
                    node_compat: true,
                    node_globals: NodeGlobals::Unspecified,
                    env: vec![],
                })
            );
        }
    }

    #[test]
    fn test_command_leaves_remote_decision_to_the_environment_without_a_flag() {
        assert_eq!(
            parse_args(args(&["test", "a.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string()],
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn test_command_double_dash_keeps_remote_flags_as_patterns() {
        assert_eq!(
            parse_args(args(&["test", "--", "--allow-remote", "--no-allow-remote"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec![
                    "--allow-remote".to_string(),
                    "--no-allow-remote".to_string()
                ],
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn test_command_rejects_contradictory_remote_flags() {
        assert_eq!(
            parse_args(args(&[
                "--allow-remote",
                "test",
                "--no-allow-remote",
                "a.test.js"
            ])),
            Err("`--allow-remote` and `--no-allow-remote` cannot be used together".to_string())
        );
    }

    #[test]
    fn test_command_rejects_unknown_options() {
        assert_eq!(
            parse_args(args(&["test", "--unknown", "a.test.js"])),
            Err("unknown option `--unknown`".to_string())
        );
    }

    #[test]
    fn run_command_carries_the_remote_choice() {
        assert_eq!(
            parse_args(args(&["--no-allow-remote", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Disabled,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[cfg(feature = "npm")]
    #[test]
    fn npm_flags_parse_for_run_and_test_and_reject_types() {
        assert_eq!(
            parse_args(args(&[
                "--no-npm",
                "--no-peer",
                "--frozen-lockfile",
                "--offline",
                "main.js"
            ])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags {
                    enabled: false,
                    frozen_lockfile: true,
                    offline: true,
                    auto_install_peers: false,
                    npm_cjs: true,
                    allow_native: false,
                },
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&[
                "test",
                "--no-peer",
                "--frozen-lockfile",
                "--offline",
                "a.test.js"
            ])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string()],
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags {
                    enabled: true,
                    frozen_lockfile: true,
                    offline: true,
                    auto_install_peers: false,
                    npm_cjs: true,
                    allow_native: false,
                },
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["--offline", "types"])),
            Err(
                "`types` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, `--offline`, or `--allow-native`"
                    .to_string()
            )
        );
    }

    #[cfg(not(feature = "npm"))]
    #[test]
    fn npm_flags_reject_when_compiled_without_npm_feature() {
        for flag in ["--no-npm", "--no-peer", "--frozen-lockfile", "--offline"] {
            assert_eq!(
                parse_args(args(&[flag, "main.js"])),
                Err(format!(
                    "`{flag}` requires `vaeljs` built with the `npm` feature"
                ))
            );
            assert_eq!(
                parse_args(args(&["test", flag, "a.test.js"])),
                Err(format!(
                    "`{flag}` requires `vaeljs` built with the `npm` feature"
                ))
            );
        }
    }

    #[test]
    fn no_node_compat_parses_for_run_and_both_test_positions() {
        assert_eq!(
            parse_args(args(&["--no-node-compat", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: false,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        for values in [
            ["--no-node-compat", "test", "a.test.js"].as_slice(),
            ["test", "--no-node-compat", "a.test.js"].as_slice(),
        ] {
            assert_eq!(
                parse_args(args(values)),
                Ok(Command::Test {
                    permissions: CliPermissions::default(),
                    filter: None,
                    patterns: vec!["a.test.js".to_string()],
                    allow_remote: AllowRemote::Unspecified,
                    config: ConfigChoice::Auto,
                    npm: NpmFlags::default(),
                    node_compat: false,
                    node_globals: NodeGlobals::Unspecified,
                    env: vec![],
                })
            );
        }
        assert_eq!(
            parse_args(args(&["--no-node-compat", "types"])),
            Err(
                "`types` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--config`, or `--no-config`"
                    .to_string()
            )
        );
    }

    #[test]
    fn config_flags_parse_and_reject_conflicts() {
        assert_eq!(
            parse_args(args(&["--config", "custom.jsonc", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Explicit(PathBuf::from("custom.jsonc")),
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["--config=custom.jsonc", "test", "a.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string()],
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Explicit(PathBuf::from("custom.jsonc")),
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["test", "--no-config", "a.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string()],
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Disabled,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["--config", "a.jsonc", "--no-config", "main.js"])),
            Err("`--config` and `--no-config` cannot be used together".to_string())
        );
        assert_eq!(
            parse_args(args(&[
                "--no-config",
                "test",
                "--config",
                "a.jsonc",
                "a.test.js"
            ])),
            Err("`--config` and `--no-config` cannot be used together".to_string())
        );
        assert_eq!(
            parse_args(args(&["--config"])),
            Err("`--config` requires a path".to_string())
        );
        assert_eq!(
            parse_args(args(&["--config=", "main.js"])),
            Err("`--config` requires a non-empty path".to_string())
        );
    }

    #[test]
    fn boolean_environment_setting_accepts_only_explicit_values() {
        for (value, expected) in [
            ("1", true),
            ("0", false),
            ("true", true),
            ("TRUE", true),
            ("False", false),
        ] {
            assert_eq!(
                parse_boolean_env(ALLOW_REMOTE_ENV, OsStr::new(value)),
                Ok(expected),
                "value {value:?}"
            );
        }
        for value in ["", "yes", "on", "2", " true", "true "] {
            assert_eq!(
                parse_boolean_env(ALLOW_REMOTE_ENV, OsStr::new(value)),
                Err(
                    "invalid VAELJS_ALLOW_REMOTE: expected `1`, `0`, `true`, or `false`"
                        .to_string()
                ),
                "value {value:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn boolean_environment_setting_rejects_non_unicode_values() {
        use std::os::unix::ffi::OsStringExt;

        let value = OsString::from_vec(vec![0xff]);
        assert_eq!(
            parse_boolean_env(ALLOW_REMOTE_ENV, &value),
            Err("invalid VAELJS_ALLOW_REMOTE: expected `1`, `0`, `true`, or `false`".to_string())
        );
    }

    #[test]
    fn types_command_parses_defaults_profiles_out_dir_and_help() {
        assert_eq!(
            parse_args(args(&["types"])),
            Ok(Command::Types {
                profile: Profile::V8,
                out_dir: None,
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--profile", "lite"])),
            Ok(Command::Types {
                profile: Profile::Lite,
                out_dir: None,
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--profile=v8", "--out-dir", "types"])),
            Ok(Command::Types {
                profile: Profile::V8,
                out_dir: Some(PathBuf::from("types")),
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--out-dir=./out", "--profile=lite"])),
            Ok(Command::Types {
                profile: Profile::Lite,
                out_dir: Some(PathBuf::from("./out")),
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--help"])),
            Ok(Command::TypesHelp)
        );
        assert_eq!(parse_args(args(&["types", "-h"])), Ok(Command::TypesHelp));
        assert_eq!(
            parse_args(args(&["types", "--profile", "unknown"])),
            Err("invalid profile `unknown`: expected `v8` or `lite`".to_string())
        );
        assert_eq!(
            parse_args(args(&["types", "--out-dir="])),
            Err("`--out-dir` requires a non-empty directory".to_string())
        );
        assert_eq!(
            parse_args(args(&["--allow-remote", "types"])),
            Err(
                "`types` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--config`, or `--no-config`"
                    .to_string()
            )
        );
    }

    #[test]
    fn types_help_ignores_leading_env_and_flags() {
        for values in [
            ["types", "--help"].as_slice(),
            ["types", "-h"].as_slice(),
            ["FOO=1", "types", "--help"].as_slice(),
            ["FOO=1", "BAR=", "types", "-h"].as_slice(),
            ["--allow-remote", "types", "--help"].as_slice(),
            ["--no-node-compat", "types", "-h"].as_slice(),
            ["--config", "vael.jsonc", "types", "--help"].as_slice(),
            ["FOO=1", "--no-config", "types", "-h"].as_slice(),
            ["--no-allow-remote", "FOO=1", "types", "--help"].as_slice(),
        ] {
            assert_eq!(
                parse_args(args(values)),
                Ok(Command::TypesHelp),
                "{values:?}"
            );
        }
        assert_eq!(
            parse_args(args(&["FOO=1", "test", "--help"])),
            Ok(Command::Help)
        );
        assert_eq!(
            parse_args(args(&["--allow-remote", "test", "-h"])),
            Ok(Command::Help)
        );
        assert_eq!(
            parse_args(args(&["FOO=1", "types"])),
            Err("`types` does not accept inline environment assignments".to_string())
        );
    }

    #[test]
    fn lsp_command_parses_stdio_help_and_rejects_unknown_flags() {
        assert_eq!(
            parse_args(args(&["lsp"])),
            Ok(Command::Lsp {
                profile: Profile::V8,
                node_compat: true,
                env: vec![],
                config: ConfigChoice::Auto,
                project: None,
            })
        );
        assert_eq!(
            parse_args(args(&[
                "--no-config",
                "--no-node-compat",
                "lsp",
                "--stdio",
                "--profile",
                "lite",
                "--project",
                "./app",
            ])),
            Ok(Command::Lsp {
                profile: Profile::Lite,
                node_compat: false,
                env: vec![],
                config: ConfigChoice::Disabled,
                project: Some(PathBuf::from("./app")),
            })
        );
        assert_eq!(
            parse_args(args(&[
                "lsp",
                "--config=vael.jsonc",
                "--profile=v8",
                "--project=./ws",
                "--no-node-compat",
            ])),
            Ok(Command::Lsp {
                profile: Profile::V8,
                node_compat: false,
                env: vec![],
                config: ConfigChoice::Explicit(PathBuf::from("vael.jsonc")),
                project: Some(PathBuf::from("./ws")),
            })
        );
        assert_eq!(parse_args(args(&["lsp", "--help"])), Ok(Command::LspHelp));
        assert_eq!(parse_args(args(&["lsp", "-h"])), Ok(Command::LspHelp));
        assert_eq!(
            parse_args(args(&["lsp", "--unknown"])),
            Err("unknown option `--unknown`".to_string())
        );
        assert_eq!(
            parse_args(args(&["lsp", "--stdio", "--stdio"])),
            Err("`--stdio` cannot be specified more than once".to_string())
        );
        assert_eq!(
            parse_args(args(&["lsp", "extra"])),
            Err("unexpected argument `extra`".to_string())
        );
        assert_eq!(
            parse_args(args(&["--allow-remote", "lsp"])),
            Err("`lsp` does not accept `--allow-remote` or `--no-allow-remote`".to_string())
        );
        assert_eq!(
            parse_args(args(&["lsp", "--parse-worker"])),
            Ok(Command::LspParseWorker { env: vec![] })
        );
        assert_eq!(
            parse_args(args(&["lsp", "--parse-worker", "--parse-worker"])),
            Err("`--parse-worker` cannot be specified more than once".to_string())
        );
        assert_eq!(
            parse_args(args(&["lsp", "--parse-worker", "--stdio"])),
            Err("`--parse-worker` cannot be combined with other `lsp` options".to_string())
        );
        assert_eq!(
            parse_args(args(&["--no-config", "lsp", "--parse-worker"])),
            Err("`--parse-worker` cannot be combined with other `lsp` options".to_string())
        );
    }

    #[test]
    fn program_name_from_arg0_extracts_basename_and_falls_back() {
        assert_eq!(
            program_name_from_arg0(Some(OsStr::new("/usr/local/bin/vjs")), DEFAULT_PROG_NAME),
            "vjs"
        );
        assert_eq!(
            program_name_from_arg0(Some(OsStr::new("./foo/my-vjs")), DEFAULT_PROG_NAME),
            "my-vjs"
        );
        assert_eq!(
            program_name_from_arg0(Some(OsStr::new("vael")), DEFAULT_PROG_NAME),
            "vael"
        );
        assert_eq!(
            program_name_from_arg0(Some(OsStr::new(r"C:\bin\vjs.exe")), DEFAULT_PROG_NAME),
            "vjs"
        );
        assert_eq!(
            program_name_from_arg0(Some(OsStr::new(r"C:\bin\VJS.EXE")), DEFAULT_PROG_NAME),
            "VJS"
        );
        assert_eq!(
            program_name_from_arg0(None, DEFAULT_PROG_NAME),
            DEFAULT_PROG_NAME
        );
        for invalid in ["", "/", r"C:\", ".exe", "my vjs", "vjs\n", "vjs\r", "vjs\0"] {
            assert_eq!(
                program_name_from_arg0(Some(OsStr::new(invalid)), DEFAULT_PROG_NAME),
                DEFAULT_PROG_NAME,
                "input: {invalid:?}"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert_eq!(
                program_name_from_arg0(
                    Some(OsStr::from_bytes(b"/tmp/\xff\xfe")),
                    DEFAULT_PROG_NAME
                ),
                DEFAULT_PROG_NAME
            );
        }
    }

    #[test]
    fn db_command_parses_config_and_rejects_unrelated_global_flags() {
        assert_eq!(
            parse_args(args(&["--allow-remote", "db", "migrate", "status"])),
            Err("`db` does not accept `--allow-remote` or `--no-allow-remote`".to_string())
        );
        assert_eq!(
            parse_args(args(&["--no-node-compat", "db", "migrate", "status"])),
            Err("`db` does not accept `--no-node-compat`".to_string())
        );
        #[cfg(feature = "npm")]
        assert_eq!(
            parse_args(args(&["--offline", "db", "migrate", "status"])),
            Err("`db` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, `--offline`, or `--allow-native`".to_string())
        );
        #[cfg(not(feature = "vael-db"))]
        assert_eq!(
            parse_args(args(&["db", "migrate", "status"])),
            Err("`db` commands require `vaeljs` built with the `vael-db` feature".to_string())
        );
        #[cfg(feature = "vael-db")]
        {
            assert_eq!(
                parse_args(args(&["db", "--help"])),
                Ok(Command::Db {
                    command: super::db_cli::DbCommand::DbHelp,
                    env: vec![]
                })
            );
            assert_eq!(
                parse_args(args(&[
                    "--config",
                    "custom.jsonc",
                    "db",
                    "migrate",
                    "status"
                ])),
                Ok(Command::Db {
                    command: super::db_cli::DbCommand::Migrate(Box::new(
                        super::db_cli::MigrateRequest::Status {
                            common: super::db_cli::CommonCliOptions {
                                config: ConfigChoice::Explicit(PathBuf::from("custom.jsonc")),
                                url: None,
                                driver: None,
                                host: None,
                                port: None,
                                database: None,
                                user: None,
                                password: None,
                                tls: None,
                                tls_mode: None,
                                ca_file: None,
                                dir: None,
                                table: None,
                                schema: None,
                                module: None,
                                lock_timeout_ms: None,
                                baseline_version: None,
                                managed_objects: None,
                                bindings: std::collections::BTreeMap::new(),
                            },
                            json: false,
                        }
                    )),
                    env: vec![]
                })
            );
        }
    }

    fn env_pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn eval_flag_parses_forms_and_keeps_flags_on_either_side() {
        assert_eq!(
            parse_args(args(&["-e", "console.log(1)"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Eval("console.log(1)".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["--eval", "const n: number = 1"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Eval("const n: number = 1".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&[
                "--no-node-compat",
                "--eval=console.log(1)",
                "--no-config"
            ])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Eval("console.log(1)".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Disabled,
                npm: NpmFlags::default(),
                node_compat: false,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["-e", "console.log(1)", "--no-node-compat"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Eval("console.log(1)".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: false,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn eval_flag_rejects_missing_duplicate_and_combined_arguments() {
        assert_eq!(
            parse_args(args(&["-e"])),
            Err("`-e`/`--eval` requires code".to_string())
        );
        assert_eq!(
            parse_args(args(&["--eval"])),
            Err("`-e`/`--eval` requires code".to_string())
        );
        assert_eq!(
            parse_args(args(&["-e", "1", "--eval", "2"])),
            Err("`-e`/`--eval` cannot be specified more than once".to_string())
        );
        assert_eq!(
            parse_args(args(&["--eval=1", "-e", "2"])),
            Err("`-e`/`--eval` cannot be specified more than once".to_string())
        );
        for values in [
            ["-e", "1", "foo.js"].as_slice(),
            ["-e", "1", "test", "a.js"].as_slice(),
            ["-e", "1", "types"].as_slice(),
            ["-e", "1", "lsp"].as_slice(),
            ["--eval", "1", "db"].as_slice(),
        ] {
            assert_eq!(
                parse_args(args(values)),
                Err("`-e`/`--eval` cannot be combined with a file, URL, or subcommand".to_string()),
                "{values:?}"
            );
        }
    }

    #[test]
    fn inline_env_parses_before_target_eval_and_subcommand() {
        assert_eq!(
            parse_args(args(&["MY_VAR=test", "./script.vjs"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("./script.vjs".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("MY_VAR", "test")]),
            })
        );
        assert_eq!(
            parse_args(args(&[
                "MY_VAR=hello",
                "--no-config",
                "-e",
                "console.log(1)"
            ])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Eval("console.log(1)".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Disabled,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("MY_VAR", "hello")]),
            })
        );
        assert_eq!(
            parse_args(args(&["--no-config", "MY_VAR=hello", "-e", "1"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Eval("1".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Disabled,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("MY_VAR", "hello")]),
            })
        );
        assert_eq!(
            parse_args(args(&["A=1", "B=2", "test", "./a.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["./a.test.js".to_string()],
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("A", "1"), ("B", "2")]),
            })
        );
        assert_eq!(
            parse_args(args(&["FOO=1", "FOO=2", "FOO=a=b=c", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("FOO", "1"), ("FOO", "2"), ("FOO", "a=b=c")]),
            })
        );
        assert_eq!(
            parse_args(args(&["FOO=", "--", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("FOO", "")]),
            })
        );
        assert_eq!(parse_args(args(&["FOO=1", "--help"])), Ok(Command::Help));
        assert_eq!(parse_args(args(&["FOO=1", "-V"])), Ok(Command::Version));
        assert_eq!(
            parse_args(args(&["FOO=1", "types"])),
            Err("`types` does not accept inline environment assignments".to_string())
        );
    }

    #[test]
    fn inline_env_does_not_swallow_paths_urls_or_flags() {
        for value in [
            "./a=b.vjs",
            "/tmp/a=b.js",
            r"C:\a=b.ts",
            "https://x.test/?a=b",
            "1A=val",
            "=val",
            "a-b=val",
            "123=x.vjs",
        ] {
            let parsed = parse_args(args(&[value])).unwrap_or_else(|err| panic!("{value}: {err}"));
            let Command::Run { input, env, .. } = parsed else {
                panic!("{value} parsed as {parsed:?}");
            };
            assert!(env.is_empty(), "{value} was treated as an env assignment");
            match value {
                "https://x.test/?a=b" => {
                    assert_eq!(input, super::Input::Url(value.to_string()));
                }
                _ => assert_eq!(input, super::Input::Path(PathBuf::from(value))),
            }
        }
        assert_eq!(
            parse_args(args(&["--config=custom.jsonc", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path("main.js".into()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Explicit(PathBuf::from("custom.jsonc")),
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn inline_env_rejects_nul_without_echoing_the_value() {
        let secret = "super-secret-value";
        let mut raw = OsString::from("FOO=");
        raw.push(secret);
        raw.push("\0tail");
        let error = parse_args(vec![raw, OsString::from("main.js")]).unwrap_err();
        assert_eq!(
            error,
            "environment variable values must not contain NUL bytes"
        );
        assert!(!error.contains(secret));
    }

    #[cfg(unix)]
    #[test]
    fn inline_env_rejects_non_utf8_values_and_keeps_other_non_utf8_paths() {
        use std::os::unix::ffi::OsStringExt;

        let mut assigned = b"FOO=".to_vec();
        assigned.push(0xff);
        let error = parse_args(vec![OsString::from_vec(assigned)]).unwrap_err();
        assert_eq!(error, "environment variable values must be valid UTF-8");

        let path = OsString::from_vec(vec![0xff, b'=', b'x']);
        assert_eq!(
            parse_args(vec![path.clone()]),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: super::Input::Path(PathBuf::from(path)),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[cfg(feature = "vael-db")]
    #[test]
    fn db_json_usage_skips_leading_env_and_global_option_values() {
        assert!(super::db_args_want_json(&args(&[
            "PGPASSWORD=secret-should-not-leak",
            "db",
            "migrate",
            "status",
            "--json",
            "--unknown-flag",
        ])));
        assert!(super::db_args_want_json(&args(&[
            "--config",
            "custom.jsonc",
            "PGPASSWORD=secret-should-not-leak",
            "db",
            "migrate",
            "status",
            "--json",
            "--bad-flag",
        ])));
        assert!(super::db_args_want_json(&args(&[
            "-e",
            "console.log(1)",
            "--config",
            "vael.jsonc",
            "db",
            "--json",
        ])));
        assert!(!super::db_args_want_json(&args(&[
            "PGPASSWORD=secret-should-not-leak",
            "main.js",
            "--json",
        ])));
        assert!(!super::db_args_want_json(&args(&[
            "db",
            "migrate",
            "status",
            "--unknown-flag",
        ])));
        // The value of `--config` is not the command, and is not `--json`.
        assert!(!super::db_args_want_json(&args(&[
            "--config", "--json", "db", "migrate", "status",
        ])));
        assert!(!super::db_args_want_json(&args(&[
            "123=x.vjs",
            "db",
            "--json",
        ])));

        let mut nul = OsString::from("PGPASSWORD=");
        nul.push("secret-should-not-leak");
        nul.push("\0tail");
        assert!(super::db_args_want_json(&[
            nul,
            OsString::from("db"),
            OsString::from("migrate"),
            OsString::from("status"),
            OsString::from("--json"),
            OsString::from("--unknown-flag"),
        ]));

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;

            let mut assigned = b"PGPASSWORD=".to_vec();
            assigned.extend_from_slice(b"secret-should-not-leak");
            assigned.push(0xff);
            assert!(super::db_args_want_json(&[
                OsString::from_vec(assigned),
                OsString::from("db"),
                OsString::from("--json"),
                OsString::from("--unknown-flag"),
            ]));

            let path = OsString::from_vec(vec![0xff, b'=', b'x']);
            assert!(!super::db_args_want_json(&[
                path,
                OsString::from("db"),
                OsString::from("--json"),
            ]));
        }
    }

    #[cfg(unix)]
    #[test]
    fn eval_rejects_non_utf8_code() {
        use std::os::unix::ffi::OsStringExt;

        let error = parse_args(vec![
            OsString::from("-e"),
            OsString::from_vec(vec![0xff, 0xfe]),
        ])
        .unwrap_err();
        assert_eq!(error, "--eval code must be valid UTF-8");

        let mut equals = b"--eval=".to_vec();
        equals.push(0xff);
        let error = parse_args(vec![OsString::from_vec(equals)]).unwrap_err();
        assert_eq!(error, "--eval code must be valid UTF-8");
    }

    #[test]
    fn strip_windows_verbatim_prefix_is_lossless_and_drive_guarded() {
        let cases: &[(&str, &str)] = &[
            (r"\\?\C:\foo", r"C:\foo"),
            ("//?/C:/foo", "C:/foo"),
            (r"\\?\UNC\srv\sh", r"\\srv\sh"),
            ("//?/UNC/srv/sh", "//srv/sh"),
            (
                r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\foo",
                r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\foo",
            ),
            ("//?//etc", "//?//etc"),
            ("/tmp/foo", "/tmp/foo"),
        ];
        for (input, expected) in cases {
            let stripped = super::strip_windows_verbatim_prefix(std::path::Path::new(input));
            assert_eq!(stripped.to_str(), Some(*expected), "{input:?}");
        }

        #[cfg(unix)]
        {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};

            let non_utf8 = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![
                b'/', b't', b'm', b'p', b'/', 0xff,
            ]));
            assert_eq!(
                super::strip_windows_verbatim_prefix(&non_utf8)
                    .as_os_str()
                    .as_bytes(),
                b"/tmp/\xff"
            );
        }
    }

    #[test]
    fn help_is_short_and_names_eval_env_and_docs() {
        let text = super::help("vjs");
        assert!(text.lines().count() < 46, "{}", text.lines().count());
        for expected in [
            "-e, --eval <code>",
            "KEY=VALUE",
            "https://vaeljs.com/cli/commands/",
            "vjs ./app.vts",
            "vjs MY_VAR=test ./script.vjs",
            "vjs test \"tests/**/*.test.vts\"",
            "tasks [name] [args...]",
        ] {
            assert!(text.contains(expected), "missing {expected:?}: {text}");
        }
        #[cfg(feature = "vael-env")]
        assert!(
            text.contains(
                "vjs MY_VAR=test -e \"import { get } from 'vael:os/env'; console.log(get('MY_VAR'));\""
            ),
            "{text}"
        );
        #[cfg(not(feature = "vael-env"))]
        {
            assert!(text.contains("vjs -e \"console.log(1 + 1);\""), "{text}");
            assert!(!text.contains("vael:os/env"), "{text}");
        }
        let renamed = super::help("my-vjs");
        assert!(renamed.contains("my-vjs [KEY=VALUE...]"));
        assert!(!renamed.contains("  vjs "));
    }

    #[test]
    fn tasks_subcommand_parses_without_loading_a_manifest() {
        assert_eq!(
            parse_args(args(&["tasks"])),
            Ok(Command::TasksList {
                config: ConfigChoice::Auto,
            })
        );
        assert_eq!(
            parse_args(args(&["FOO=secret", "tasks", "-h"])),
            Ok(Command::TasksHelp)
        );
        assert_eq!(
            parse_args(args(&["tasks", "--help"])),
            Ok(Command::TasksHelp)
        );
        assert_eq!(
            parse_args(args(&["ENV=prod", "tasks", "build", "--watch"])),
            Ok(Command::TasksRun {
                from_subcommand: true,
                name: "build".to_string(),
                args: vec!["--watch".to_string()],
                config: ConfigChoice::Auto,
                env: vec![("ENV".to_string(), "prod".to_string())],
            })
        );
        assert_eq!(
            parse_args(args(&[
                "tasks",
                "--config",
                "vael.jsonc",
                "ENV=prod",
                "build",
                "extra",
            ])),
            Ok(Command::TasksRun {
                from_subcommand: true,
                name: "build".to_string(),
                args: vec!["extra".to_string()],
                config: ConfigChoice::Explicit(PathBuf::from("vael.jsonc")),
                env: vec![("ENV".to_string(), "prod".to_string())],
            })
        );
        assert_eq!(
            parse_args(args(&["tasks", "ENV=prod"])).unwrap_err(),
            "KEY=VALUE requires a task name"
        );
        #[cfg(feature = "npm")]
        assert_eq!(
            parse_args(args(&["add"])).unwrap_err(),
            "`add` requires at least one package specifier"
        );
        #[cfg(not(feature = "npm"))]
        assert_eq!(
            parse_args(args(&["add"])).unwrap_err(),
            "`add` requires `vaeljs` built with the `npm` feature"
        );
        assert_eq!(
            parse_args(args(&["install", "npm:foo"])).unwrap_err(),
            super::add_install_cli::install_positionals()
        );
    }
}
