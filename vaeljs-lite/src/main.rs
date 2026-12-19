//! Command-line entry point for VaelJS Lite on QuickJS.

// CLI startup applies inline environment assignments through the unsafe
// process-env boundary; `apply_inline_env` carries the localized allow and
// documents the single-threaded startup invariant. Every other item stays
// unsafe-free.
#![deny(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vaeljs_dts::Profile;
#[cfg(feature = "npm")]
use vaeljs_lite_core::NpmOptions;
#[cfg(feature = "remote")]
use vaeljs_lite_core::RemoteOptions;
use vaeljs_lite_core::{Error, ImportResolver, Runtime, RuntimeOptions, TestReport};
use vaeljs_manifest::{
    Compat, CompatCapabilities, EffectiveCompat, EntryConfig, EntryDiscovery, LoadedConfig,
    MANIFEST_FILE_NAMES,
};

mod add_install_cli;
mod repl_cli;
mod tasks_cli;

/// Default program name shown when `argv[0]` is missing or unusable.
const DEFAULT_PROG_NAME: &str = "vjs-lite";
/// Exit code for a module or test that failed while loading or running.
const EXIT_RUNTIME_FAILURE: u8 = 1;
/// Exit code for a command vjs-lite could not start.
const EXIT_STARTUP_FAILURE: u8 = 2;

/// Persistent remote-loading setting for both run and test commands.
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
        Err(message) => return startup_failure(&prog_name, &message),
    };

    match command {
        Command::Help => {
            print!("{}", help(&prog_name));
            ExitCode::SUCCESS
        }
        Command::Version => {
            println!("vjs-lite {}", env!("CARGO_PKG_VERSION"));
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
                        remote: cfg!(feature = "remote"),
                        npm: cfg!(feature = "npm"),
                        native_addons: false,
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
    }
}

fn startup_failure(prog_name: &str, message: &str) -> ExitCode {
    let message = vaeljs_std::repl::sanitize_terminal_text(message);
    eprintln!("{prog_name}: {message}");
    eprintln!("Try '{prog_name} --help'.");
    ExitCode::from(EXIT_STARTUP_FAILURE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NpmFlags {
    enabled: bool,
    frozen_lockfile: bool,
    auto_install_peers: bool,
    offline: bool,
    npm_cjs: bool,
}

impl Default for NpmFlags {
    fn default() -> Self {
        Self {
            enabled: true,
            frozen_lockfile: false,
            auto_install_peers: true,
            offline: false,
            npm_cjs: true,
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
enum ConfigChoice {
    Auto,
    Disabled,
    Explicit(PathBuf),
}

impl ConfigChoice {
    fn set_explicit(&mut self, path: PathBuf) -> Result<(), String> {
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

    fn set_disabled(&mut self) -> Result<(), String> {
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AllowRemote {
    Unspecified,
    #[cfg_attr(not(feature = "remote"), allow(dead_code))]
    Enabled,
    Disabled,
}

impl AllowRemote {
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

/// Whether the collected environment entries carry a positive native
/// permission rule (`VAELJS_ALLOW_NATIVE=1`, a non-empty rule body, or a
/// `--allow-native*` token in `VAELJS_PERMISSIONS`). Lite has no native
/// addon engine, so any such grant fails closed at startup.
fn env_entries_have_positive_native(entries: &[(String, String)]) -> bool {
    entries.iter().any(|(key, value)| {
        if key.eq_ignore_ascii_case("VAELJS_ALLOW_NATIVE") {
            !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
        } else if key.eq_ignore_ascii_case("VAELJS_PERMISSIONS") {
            value
                .split_whitespace()
                .any(|token| token.starts_with("--allow-native"))
        } else {
            false
        }
    })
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
        if env_entries_have_positive_native(&entries) {
            return Err(
                "ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_string(),
            );
        }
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
    if composed.policy.layers().any(|layer| {
        layer.has_positive_domain(vaeljs_module_policy::permissions::PermissionDomain::Native)
    }) {
        return Err(
            "ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_string(),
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

fn resolve_allow_remote(choice: AllowRemote) -> Result<bool, String> {
    let configured = match std::env::var_os(ALLOW_REMOTE_ENV) {
        Some(value) => parse_boolean_env(ALLOW_REMOTE_ENV, &value)?,
        None => false,
    };
    let enabled = match choice {
        AllowRemote::Unspecified => configured,
        AllowRemote::Enabled => true,
        AllowRemote::Disabled => false,
    };
    #[cfg(not(feature = "remote"))]
    if enabled {
        return Err(
            "`VAELJS_ALLOW_REMOTE` requires `vaeljs-lite` built with the `remote` feature"
                .to_string(),
        );
    }
    Ok(enabled)
}

/// The Node.js global-installer choice made on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeGlobals {
    Unspecified,
    Enabled,
    Disabled,
}

impl NodeGlobals {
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

fn parse_boolean_env(name: &str, value: &OsStr) -> Result<bool, String> {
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
    // spellings in `is_permission_flag` have been excluded. Lite rejects
    // positive native grants; negative native rules remain portable.
    if is_permission_flag(text) {
        record_permission_flag(text, permissions)?;
        if text.starts_with("--allow-native") {
            return Err(
                "ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_owned(),
            );
        }
        return Ok(Some(1));
    }
    match text {
        "--allow-native" => {
            Err("ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_owned())
        }
        _ if text.starts_with("--allow-native=") => {
            Err("ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_owned())
        }
        "--allow-remote" => {
            #[cfg(not(feature = "remote"))]
            return Err(
                "`--allow-remote` requires `vaeljs-lite` built with the `remote` feature"
                    .to_string(),
            );
            #[cfg(feature = "remote")]
            {
                allow_remote.choose(AllowRemote::Enabled)?;
                Ok(Some(1))
            }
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
            return Err(
                "`--no-npm` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.enabled = false;
                Ok(Some(1))
            }
        }
        "--no-peer" => {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--no-peer` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.auto_install_peers = false;
                Ok(Some(1))
            }
        }
        "--no-npm-cjs" => {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--no-npm-cjs` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.npm_cjs = false;
                Ok(Some(1))
            }
        }
        "--frozen-lockfile" => {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--frozen-lockfile` requires `vaeljs-lite` built with the `npm` feature"
                    .to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.frozen_lockfile = true;
                Ok(Some(1))
            }
        }
        "--offline" => {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--offline` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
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
                        "`types` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, or `--offline`"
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
            "lsp" => {
                permissions.reject_on("lsp")?;
                reject_node_globals_flag("lsp", node_globals)?;
                return Err("`lsp` is not available in vjs-lite".to_string());
            }
            "db" => {
                permissions.reject_on("db")?;
                reject_node_globals_flag("db", node_globals)?;
                return Err("`db` is not available in vjs-lite".to_string());
            }
            "add" => {
                if rest.len() == 2 && matches!(rest[1].to_str(), Some("-h" | "--help")) {
                    return Ok(Command::AddHelp);
                }
                permissions.reject_on("add")?;
                reject_node_globals_flag("add", node_globals)?;
                #[cfg(not(all(feature = "remote", feature = "npm")))]
                {
                    let _ = (config, npm, add_prefix);
                    return Err("`add` requires vjs-lite built with the remote feature".to_string());
                }
                #[cfg(all(feature = "remote", feature = "npm"))]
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
                if add_install_cli::install_has_positional(&rest[1..]) {
                    return Err(add_install_cli::install_positionals());
                }
                #[cfg(not(all(feature = "remote", feature = "npm")))]
                {
                    let _ = (config, npm);
                    return Err(
                        "`install` requires vjs-lite built with the remote feature".to_string()
                    );
                }
                #[cfg(all(feature = "remote", feature = "npm"))]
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

/// Parses `vjs-lite test <file-or-glob>...`.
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
        if !after_double_dash
            && arg
                .to_str()
                .is_some_and(|flag| flag == "--allow-native" || flag.starts_with("--allow-native="))
        {
            return Err(
                "ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_owned(),
            );
        }
        if !after_double_dash && add_install_cli::is_lifecycle_switch(arg) {
            return Err(add_install_cli::LIFECYCLE_POSITION.to_owned());
        }
        if !after_double_dash && arg.to_str().is_some_and(is_permission_flag) {
            let flag = arg.to_str().unwrap_or_default();
            record_permission_flag(flag, &mut permissions)?;
            if flag.starts_with("--allow-native") {
                return Err(
                    "ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons".to_owned(),
                );
            }
            index += 1;
            continue;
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
            #[cfg(not(feature = "remote"))]
            return Err(
                "`--allow-remote` requires `vaeljs-lite` built with the `remote` feature"
                    .to_string(),
            );
            #[cfg(feature = "remote")]
            {
                allow_remote.choose(AllowRemote::Enabled)?;
                index += 1;
                continue;
            }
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
                "`--no-npm-cjs` requires `vaeljs-lite` built with the `npm` feature".to_string(),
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
            return Err(
                "`--no-npm` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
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
                "`--frozen-lockfile` requires `vaeljs-lite` built with the `npm` feature"
                    .to_string(),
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
            return Err(
                "`--no-peer` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.auto_install_peers = false;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--offline" {
            #[cfg(not(feature = "npm"))]
            return Err(
                "`--offline` requires `vaeljs-lite` built with the `npm` feature".to_string(),
            );
            #[cfg(feature = "npm")]
            {
                npm.offline = true;
                index += 1;
                continue;
            }
        }
        if !after_double_dash && value == "--no-config" {
            config.set_disabled()?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-node-compat" {
            node_compat = false;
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

/// Parses `vjs-lite types [--profile <lite|v8>] [--out-dir <dir>]`.
fn parse_types_args(args: &[OsString]) -> Result<Command, String> {
    if args
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| add_install_cli::is_lifecycle_switch(arg))
    {
        return Err(add_install_cli::LIFECYCLE_POSITION.to_owned());
    }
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
                .ok_or_else(|| "`--profile` requires a value (`lite` or `v8`)".to_string())?;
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
        profile: profile.unwrap_or(Profile::Lite),
        out_dir,
    })
}

fn parse_profile(value: &str) -> Result<Profile, String> {
    match value {
        "lite" => Ok(Profile::Lite),
        "v8" => Ok(Profile::V8),
        _ => Err(format!(
            "invalid profile `{value}`: expected `lite` or `v8`"
        )),
    }
}

/// Decides whether an input names a local path or a remote URL (`https:`,
/// `http:`, `gh:`, `github:`, `jsr:`).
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
        let jsr = text
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("jsr:"));
        if https || http || github || jsr {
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

fn create_runtime(
    allow_remote: bool,
    resolver: Option<ImportResolver>,
    npm: NpmFlags,
    compat: EffectiveCompat,
    discover_project_config: bool,
    options: RuntimeOptions,
) -> Result<Runtime, Error> {
    let mut options = options
        .with_node_compat(compat.node_compat)
        .with_node_globals(compat.node_globals);
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    {
        options = options.with_worker_host(compat.node_compat);
    }
    #[cfg(feature = "remote")]
    if allow_remote {
        options = options.with_remote(RemoteOptions::new());
    }
    #[cfg(not(feature = "remote"))]
    let _ = allow_remote;
    if let Some(resolver) = resolver {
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
        return startup_failure(
            prog_name,
            "ERR_NATIVE_UNSUPPORTED_ENGINE: vjs-lite cannot load native addons",
        );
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
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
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
        Input::Eval(code) => {
            let eval_path = eval_path.unwrap_or_else(eval_source_path);
            let Some(name) = eval_path.to_str() else {
                eprintln!("{prog_name}: eval module name must be valid UTF-8");
                return ExitCode::from(EXIT_STARTUP_FAILURE);
            };
            runtime.run_source(name, code)
        }
        Input::Url(url) => {
            #[cfg(feature = "remote")]
            {
                runtime.run_url(url)
            }
            #[cfg(not(feature = "remote"))]
            {
                let _ = url;
                eprintln!(
                    "{prog_name}: remote module loading requires `vaeljs-lite` built with the `remote` feature"
                );
                return ExitCode::from(EXIT_STARTUP_FAILURE);
            }
        }
    };
    match result {
        Ok(()) => {
            if let Some(code) = runtime.exit_code() {
                ExitCode::from((code & 0xff) as u8)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => {
            eprintln!("{prog_name}: {error}");
            ExitCode::from(exit_code(&error))
        }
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

/// Expands the arguments, then runs each file in a fresh QuickJS runtime.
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

/// Maps an error to the exit code the V8 `vaeljs` command uses.
fn exit_code(error: &Error) -> u8 {
    match error {
        Error::Module { .. }
        | Error::TypeScript { .. }
        | Error::RemoteTypeScript { .. }
        | Error::UnhandledRejection { .. }
        | Error::NonConvergingJobs { .. }
        | Error::TestRunner(_) => EXIT_RUNTIME_FAILURE,
        Error::Init { .. }
        | Error::Entry { .. }
        | Error::UnsupportedEntry { .. }
        | Error::RemoteDisabled
        | Error::RemoteEntry { .. }
        | Error::RuntimeConsumed => EXIT_STARTUP_FAILURE,
        _ => EXIT_STARTUP_FAILURE,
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

fn types_help(prog_name: &str) -> String {
    format!(
        "\
vaeljs-lite {}
Emit TypeScript declarations (.d.ts) for VaelJS globals and `vael:*` built-in modules.

Usage:
  {prog_name} types [options]

Options:
  --profile <lite|v8>  runtime profile to emit (`lite` or `v8`, default `lite`)
  --out-dir <dir>      write the types/ directory layout instead of stdout
  -h, --help           show this help

Examples:
  {prog_name} types > vjs-lite.d.ts
  {prog_name} types --profile v8 > vjs.d.ts
  {prog_name} types --out-dir ./types

Docs: https://vaeljs.com/cli/commands/
",
        env!("CARGO_PKG_VERSION")
    )
}

/// The default `--help` text, shared by `<prog_name> --help` and `<prog_name> test --help`.
///
/// Kept to one screen. Module lists and remote limits live at the docs URL.
/// Every option named here is one the parser accepts. Usage says `<file|url>`
/// only when `remote` is enabled. The `-e` example uses `vael:os/env` only when
/// that feature is enabled; otherwise it is a plain `console.log` so the sample
/// still runs.
fn help(prog_name: &str) -> String {
    // `concat!` keeps the leading spaces. A `\` line continuation would drop them.
    #[cfg(all(feature = "remote", feature = "npm"))]
    let remote_options = concat!(
        "  --allow-remote       allow https:, gh:, github:, jsr:, and npm: fetches\n",
        "  --no-allow-remote    force remote loading off, overriding VAELJS_ALLOW_REMOTE\n",
        "  --no-npm             disable npm: and package.json module resolution\n",
        "  --no-npm-cjs         keep npm: ESM loading but reject CommonJS package files\n",
        "  --frozen-lockfile    refuse npm resolutions not pinned in vael.lock\n",
        "  --no-peer            do not auto-install missing peer dependencies\n",
        "  --offline            refuse network fetches; serve npm packages from the cache\n",
    );
    #[cfg(all(feature = "remote", not(feature = "npm")))]
    let remote_options = concat!(
        "  --allow-remote       allow https:, gh:, github:, and jsr: loads\n",
        "  --no-allow-remote    force remote loading off, overriding VAELJS_ALLOW_REMOTE\n",
    );
    #[cfg(not(feature = "remote"))]
    let remote_options = "";

    #[cfg(feature = "remote")]
    let input_placeholder = "<file|url>";
    #[cfg(not(feature = "remote"))]
    let input_placeholder = "<file>";

    #[cfg(all(feature = "remote", feature = "npm"))]
    let add_install_lines = concat!(
        "  add <specifier>... — add a package and update vael.lock\n",
        "  install — cache declared dependencies (does not prune)\n",
    );
    #[cfg(not(all(feature = "remote", feature = "npm")))]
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
vaeljs-lite {version}
Run an ECMAScript module, erasable TypeScript, or inline code on QuickJS.
Usage:
  {prog_name} [KEY=VALUE...] [options] {input_placeholder} [args...]
  {prog_name} [KEY=VALUE...] [options] -e <code> [-- args...]
  {prog_name} [KEY=VALUE...] <subcommand> [options]

Subcommands:
{add_install_lines}  test <file-or-glob>... — run test files
  types [--profile <lite|v8>] [--out-dir <dir>] — emit .d.ts declarations
  tasks [name] [args...] — list or run project tasks
  repl [options] — interactive shell (also with no arguments on a terminal)
Options:
  -e, --eval <code>    evaluate code instead of a file
{remote_options}  --only-explicit      use only CLI permission flags (ignore VAELJS_* env and vael.jsonc permissions)
  --allow-<domain>     grant a permission domain (e.g. --allow-env=read@glob:APP_*)
  --deny-<domain>      deny a permission domain (e.g. --deny-fs=write@path:./secret)
  --allow-all/--deny-all  grant/deny every permission domain
  --no-node-compat     disable built-in node:* compatibility modules
  --local-cjs-root <dir>  grant confined createRequire() to local scripts (run only)
  --node-globals       install Node.js globals on globalThis (default: off)
  --no-node-globals    force Node.js globals off, overriding VAELJS_NODE_GLOBALS
  --config <path>      use an explicit vael.jsonc or vael.json
  --no-config          disable vael.jsonc and vael.json discovery
                       manifest compat sets per-entry nodeGlobals, nodeCompat, npmCjs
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
    use super::{
        AllowRemote, CliPermissions, Command, ConfigChoice, DEFAULT_PROG_NAME, Input, NodeGlobals,
        NpmFlags, parse_args, program_name_from_arg0,
    };
    #[cfg(feature = "remote")]
    use super::{classify_input, parse_boolean_env};
    use std::ffi::{OsStr, OsString};
    use std::path::PathBuf;
    use vaeljs_dts::Profile;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_test_subcommand_and_patterns() {
        assert_eq!(
            parse_args(args(&["test", "a.test.js", "b/*.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["a.test.js".to_string(), "b/*.test.js".to_string()],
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
    fn test_subcommand_supports_help_and_double_dash() {
        assert_eq!(parse_args(args(&["test", "--help"])), Ok(Command::Help));
        assert_eq!(
            parse_args(args(&["test", "--", "-weird.test.js"])),
            Ok(Command::Test {
                permissions: CliPermissions::default(),
                filter: None,
                patterns: vec!["-weird.test.js".to_string()],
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
    fn test_subcommand_rejects_empty_and_unknown_options() {
        assert_eq!(
            parse_args(args(&["test"])),
            Err("no test files or globs given".to_string())
        );
        assert_eq!(
            parse_args(args(&["test", "--unknown", "a.test.js"])),
            Err("unknown option `--unknown`".to_string())
        );
    }

    #[test]
    fn config_flags_parse_and_reject_conflicts() {
        assert_eq!(
            parse_args(args(&["--config", "custom.jsonc", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: Input::Path(PathBuf::from("main.js")),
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
            parse_args(args(&["--no-node-compat", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: Input::Path(PathBuf::from("main.js")),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: false,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["test", "--no-node-compat", "a.test.js"])),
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
        assert_eq!(
            parse_args(args(&["--config", "a.jsonc", "--no-config", "main.js"])),
            Err("`--config` and `--no-config` cannot be used together".to_string())
        );
        assert_eq!(
            parse_args(args(&["--config"])),
            Err("`--config` requires a path".to_string())
        );
    }

    #[test]
    #[cfg(feature = "remote")]
    fn allow_remote_and_url_inputs_parse_cleanly() {
        assert_eq!(
            parse_args(args(&["--allow-remote", "https://example.test/mod.ts"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: Input::Url("https://example.test/mod.ts".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Enabled,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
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
        assert_eq!(
            parse_args(args(&["--allow-remote", "--no-allow-remote", "main.js"])),
            Err("`--allow-remote` and `--no-allow-remote` cannot be used together".to_string())
        );
        assert_eq!(
            classify_input(&OsString::from("jsr:@scope/pkg@1.0.0")),
            Input::Url("jsr:@scope/pkg@1.0.0".to_string())
        );
        assert_eq!(
            classify_input(&OsString::from("gh:owner/repo@v1/mod.ts")),
            Input::Url("gh:owner/repo@v1/mod.ts".to_string())
        );
        assert_eq!(
            classify_input(&OsString::from("github:owner/repo@v1/mod.ts")),
            Input::Url("github:owner/repo@v1/mod.ts".to_string())
        );
        assert_eq!(
            classify_input(&OsString::from("C:\\work\\main.js")),
            Input::Path(PathBuf::from("C:\\work\\main.js"))
        );
        assert!(parse_boolean_env("VAELJS_ALLOW_REMOTE", OsStr::new("1")).unwrap());
        assert!(!parse_boolean_env("VAELJS_ALLOW_REMOTE", OsStr::new("false")).unwrap());
        assert!(parse_boolean_env("VAELJS_ALLOW_REMOTE", OsStr::new("maybe")).is_err());
    }

    #[test]
    #[cfg(feature = "npm")]
    fn npm_flags_parse_for_run_and_test() {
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
                input: Input::Path(PathBuf::from("main.js")),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags {
                    enabled: false,
                    frozen_lockfile: true,
                    offline: true,
                    auto_install_peers: false,
                    npm_cjs: true,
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
                },
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
    }

    #[test]
    fn types_command_parses_defaults_profiles_out_dir_and_help() {
        assert_eq!(
            parse_args(args(&["types"])),
            Ok(Command::Types {
                profile: Profile::Lite,
                out_dir: None,
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--profile", "v8"])),
            Ok(Command::Types {
                profile: Profile::V8,
                out_dir: None,
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--profile=lite", "--out-dir", "types"])),
            Ok(Command::Types {
                profile: Profile::Lite,
                out_dir: Some(PathBuf::from("types")),
            })
        );
        assert_eq!(
            parse_args(args(&["types", "--out-dir=./out", "--profile=v8"])),
            Ok(Command::Types {
                profile: Profile::V8,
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
            Err("invalid profile `unknown`: expected `lite` or `v8`".to_string())
        );
        assert_eq!(
            parse_args(args(&["types", "--out-dir="])),
            Err("`--out-dir` requires a non-empty directory".to_string())
        );
        assert_eq!(
            parse_args(args(&["--no-config", "types"])),
            Err(
                "`types` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--config`, or `--no-config`"
                    .to_string()
            )
        );
        assert_eq!(
            parse_args(args(&["--no-node-compat", "types"])),
            Err(
                "`types` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--config`, or `--no-config`"
                    .to_string()
            )
        );
        #[cfg(feature = "npm")]
        assert_eq!(
            parse_args(args(&["--offline", "types"])),
            Err(
                "`types` does not accept `--no-npm`, `--no-peer`, `--frozen-lockfile`, or `--offline`"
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
        #[cfg(feature = "remote")]
        assert_eq!(
            parse_args(args(&["--allow-remote", "types", "--help"])),
            Ok(Command::TypesHelp)
        );
        assert_eq!(
            parse_args(args(&["FOO=1", "test", "--help"])),
            Ok(Command::Help)
        );
        assert_eq!(
            parse_args(args(&["FOO=1", "types"])),
            Err("`types` does not accept inline environment assignments".to_string())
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
            program_name_from_arg0(Some(OsStr::new(r"C:\bin\VJS-LITE.EXE")), DEFAULT_PROG_NAME),
            "VJS-LITE"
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
                input: Input::Eval("console.log(1)".to_string()),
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
            parse_args(args(&["--eval=const n: number = 1", "--no-config"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: Input::Eval("const n: number = 1".to_string()),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Disabled,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: vec![],
            })
        );
        assert_eq!(
            parse_args(args(&["--no-node-compat", "-e", "1"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: Input::Eval("1".to_string()),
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
            parse_args(args(&["-e", "1", "--eval", "2"])),
            Err("`-e`/`--eval` cannot be specified more than once".to_string())
        );
        for values in [
            ["-e", "1", "foo.js"].as_slice(),
            ["-e", "1", "test", "a.js"].as_slice(),
            ["--eval", "1", "types"].as_slice(),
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
                input: Input::Path(PathBuf::from("./script.vjs")),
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
            parse_args(args(&["FOO=1", "FOO=", "main.js"])),
            Ok(Command::Run {
                permissions: CliPermissions::default(),
                local_cjs_root: None,
                input: Input::Path(PathBuf::from("main.js")),
                script_args: Vec::new(),
                allow_remote: AllowRemote::Unspecified,
                config: ConfigChoice::Auto,
                npm: NpmFlags::default(),
                node_compat: true,
                node_globals: NodeGlobals::Unspecified,
                env: env_pairs(&[("FOO", "1"), ("FOO", "")]),
            })
        );
        assert_eq!(parse_args(args(&["FOO=1", "--help"])), Ok(Command::Help));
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
                "https://x.test/?a=b" => assert_eq!(input, Input::Url(value.to_string())),
                _ => assert_eq!(input, Input::Path(PathBuf::from(value))),
            }
        }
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
                input: Input::Path(PathBuf::from(path)),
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
        let text = super::help("vjs-lite");
        assert!(text.lines().count() < 46, "{}", text.lines().count());
        for expected in [
            "-e, --eval <code>",
            "KEY=VALUE",
            "https://vaeljs.com/cli/commands/",
            "vjs-lite ./app.vts",
            "tasks [name] [args...]",
        ] {
            assert!(text.contains(expected), "missing {expected:?}: {text}");
        }
        #[cfg(feature = "vael-env")]
        assert!(
            text.contains(
                "vjs-lite MY_VAR=test -e \"import { get } from 'vael:os/env'; console.log(get('MY_VAR'));\""
            ),
            "{text}"
        );
        #[cfg(not(feature = "vael-env"))]
        {
            assert!(
                text.contains("vjs-lite -e \"console.log(1 + 1);\""),
                "{text}"
            );
            assert!(!text.contains("vael:os/env"), "{text}");
        }
        #[cfg(feature = "remote")]
        assert!(text.contains("<file|url>"), "{text}");
        #[cfg(not(feature = "remote"))]
        {
            assert!(text.contains(" [options] <file>"), "{text}");
            assert!(!text.contains("<file|url>"), "{text}");
        }
        let renamed = super::help("my-vjs");
        assert!(renamed.contains("my-vjs [KEY=VALUE...]"));
        assert!(!renamed.contains("  vjs-lite "));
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
            parse_args(args(&["tasks", "ENV=prod"])).unwrap_err(),
            "KEY=VALUE requires a task name"
        );
        #[cfg(all(feature = "remote", feature = "npm"))]
        assert_eq!(
            parse_args(args(&["add"])).unwrap_err(),
            "`add` requires at least one package specifier"
        );
        #[cfg(not(all(feature = "remote", feature = "npm")))]
        assert_eq!(
            parse_args(args(&["add"])).unwrap_err(),
            "`add` requires vjs-lite built with the remote feature"
        );
        assert_eq!(
            parse_args(args(&["install", "npm:foo"])).unwrap_err(),
            super::add_install_cli::install_positionals()
        );
        assert_eq!(
            parse_args(args(&["lsp"])).unwrap_err(),
            "`lsp` is not available in vjs-lite"
        );
        assert_eq!(
            parse_args(args(&["db"])).unwrap_err(),
            "`db` is not available in vjs-lite"
        );
    }
}
