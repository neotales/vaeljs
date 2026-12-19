//! Thin CLI adapter for the interactive REPL on the V8 engine.

use std::ffi::OsString;
use std::process::ExitCode;

use vaeljs_core::{ReplSession, RuntimeOptions};

use super::{
    AllowRemote, CliPermissions, Command, CompatInputs, ConfigChoice, EntryDiscovery, NodeGlobals,
    NpmFlags, consume_runtime_option,
};

/// Returns the detailed `repl --help` page for this build's capabilities.
pub(crate) fn help(prog_name: &str, capabilities: vaeljs_std::repl::HelpCapabilities) -> String {
    vaeljs_std::repl::shell_help(prog_name, capabilities)
}

/// Parses the shell-only suffix after the reserved `repl` word.
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_repl_args(
    args: &[OsString],
    root_set: bool,
    mut allow_remote: AllowRemote,
    mut node_globals: NodeGlobals,
    mut config: ConfigChoice,
    mut npm: NpmFlags,
    mut node_compat: bool,
    env: Vec<(String, String)>,
    mut permissions: CliPermissions,
) -> Result<Command, String> {
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        return Ok(Command::ReplHelp);
    }
    if root_set {
        return Err(
            "`--local-cjs-root` is only valid when running a local script file".to_string(),
        );
    }
    let mut shell = vaeljs_std::repl::ShellFlags::default();
    let mut index = 0;
    while let Some(argument) = args.get(index) {
        let text = argument.to_str();
        if let Some("-h" | "--help") = text {
            return Err("`repl --help` must be used alone".to_string());
        }
        if let Some(consumed) = vaeljs_std::repl::consume_shell_option(args, index, &mut shell)? {
            index += consumed;
            continue;
        }
        if let Some(consumed) = consume_runtime_option(
            args,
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
        match text {
            Some("--local-cjs-root") => {
                return Err(
                    "`--local-cjs-root` is only valid when running a local script file".to_string(),
                );
            }
            Some(value) if value.starts_with("--local-cjs-root=") => {
                return Err(
                    "`--local-cjs-root` is only valid when running a local script file".to_string(),
                );
            }
            Some("--") => return Err("`repl` does not accept `--`".to_string()),
            Some("-e" | "--eval") => {
                return Err("`repl` does not accept `-e`/`--eval`".to_string());
            }
            Some(value) if value.starts_with("--eval=") => {
                return Err("`repl` does not accept `-e`/`--eval`".to_string());
            }
            Some("--dev" | "-D" | "--name" | "--package-name") => {
                return Err(
                    "`--dev`, `--name`, and `--package-name` are only valid on add".to_string(),
                );
            }
            Some(value) if value.starts_with("--name=") || value.starts_with("--package-name=") => {
                return Err(
                    "`--dev`, `--name`, and `--package-name` are only valid on add".to_string(),
                );
            }
            Some(value) => {
                if super::add_install_cli::is_lifecycle_switch(argument) {
                    return Err(super::add_install_cli::LIFECYCLE_POSITION.to_owned());
                }
                if super::inline_env_assignment(value)?.is_some() {
                    return Err("`repl` does not accept inline environment assignments".to_string());
                }
                if value.starts_with('-') {
                    let name = value.split('=').next().unwrap_or(value);
                    return Err(format!("unknown option `{name}`"));
                }
                return Err("`repl` does not accept positional arguments".to_string());
            }
            None => {
                if super::os_arg_has_env_key_prefix(argument) {
                    return Err("`repl` does not accept inline environment assignments".to_string());
                }
                return Err("`repl` arguments must be valid UTF-8".to_string());
            }
        }
    }
    super::reject_node_globals_conflict(node_globals, node_compat)?;
    Ok(Command::Repl {
        allow_remote,
        config,
        npm,
        node_compat,
        node_globals,
        env,
        shell,
        permissions,
    })
}

/// Boots one REPL generation factory and runs the shared shell controller.
pub(crate) fn run(
    prog_name: &str,
    allow_remote: bool,
    config: &ConfigChoice,
    npm: NpmFlags,
    compat: CompatInputs,
    shell: vaeljs_std::repl::ShellFlags,
    permissions: CliPermissions,
) -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            eprintln!(
                "{prog_name}: {}",
                vaeljs_std::repl::sanitize_terminal_text(&format!(
                    "cannot determine working directory: {error}"
                ))
            );
            return ExitCode::from(super::EXIT_STARTUP_FAILURE);
        }
    };
    let skip_manifest_permissions =
        permissions.only_explicit || matches!(config, ConfigChoice::Disabled);
    let loaded = match super::load_config(config, skip_manifest_permissions) {
        Ok(loaded) => loaded,
        Err(message) => {
            eprintln!(
                "{prog_name}: {}",
                vaeljs_std::repl::sanitize_terminal_text(&message)
            );
            return ExitCode::from(super::EXIT_STARTUP_FAILURE);
        }
    };
    let repl_entry = cwd.join("[repl].vts");
    let (resolver, effective, manifest_permissions) = match super::config_for_entry(
        loaded.as_ref(),
        &mut EntryDiscovery::default(),
        Some(&repl_entry),
        true,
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
        Err(message) => return super::startup_failure(prog_name, &message),
    };
    let permissions_engine =
        match super::resolve_cli_permissions(&permissions, manifest_permissions, false) {
            Ok(engine) => engine,
            Err(message) => return super::startup_failure(prog_name, &message),
        };
    let discover_project_config = !matches!(config, ConfigChoice::Disabled);
    let exe = std::env::current_exe().map_or_else(
        |_| super::DEFAULT_PROG_NAME.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    let argv = vec![exe, "[repl]".to_string()];
    let mut options = vaeljs_std::repl::RunOptions::new(prog_name, cwd.clone(), argv.clone())
        .with_no_color(shell.no_color);
    if shell.no_history {
        options = options.with_no_history();
    } else if let Some(path) = shell.history_file {
        options = options.with_history_file(path);
    }
    let startup_cwd = cwd.clone();
    let make_session = move || -> Result<ReplSession, String> {
        let current = std::env::current_dir()
            .map_err(|error| format!("cannot determine working directory: {error}"))?;
        if current != startup_cwd {
            return Err(
                "process working directory changed; cannot recreate REPL realm".to_string(),
            );
        }
        let mut runtime_options = RuntimeOptions::new()
            .with_script_argv(argv.clone())
            .with_permissions_arc(std::sync::Arc::clone(&permissions_engine));
        if npm.allow_native {
            runtime_options = runtime_options.with_local_cjs_root(startup_cwd.clone());
        }
        let runtime = super::create_runtime(
            allow_remote,
            resolver.clone(),
            npm,
            effective,
            discover_project_config,
            runtime_options,
        )
        .map_err(|error| error.to_string())?;
        runtime.into_repl().map_err(|error| error.to_string())
    };
    match vaeljs_std::repl::run(options, make_session) {
        Ok(code) => ExitCode::from((code & 0xff) as u8),
        Err(vaeljs_std::repl::RunError::Startup(message)) => {
            super::startup_failure(prog_name, &message)
        }
        Err(vaeljs_std::repl::RunError::Fatal(message)) => {
            eprintln!(
                "{prog_name}: {}",
                vaeljs_std::repl::sanitize_terminal_text(&message)
            );
            ExitCode::from(super::EXIT_RUNTIME_FAILURE)
        }
    }
}
