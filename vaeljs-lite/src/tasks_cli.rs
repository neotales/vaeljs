//! `tasks` listing and execution for top-level shorthand and the `tasks` subcommand.
//!
//! `vaeljs-manifest` owns the schema and [`TaskMap::schedule`]. This module
//! selects the manifest, checks that every task cwd stays inside that
//! directory, and runs the schedule with [`Runner::run`]. Templates stay off
//! so a forwarded argument is never parsed as script source.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use neotales_exec_script::Runner;
use vaeljs_manifest::{
    MAX_DISCOVERY_DEPTH, MAX_TASK_COMMAND_BYTES, Manifest, TaskMap, TaskName, discover_manifest,
    read_regular_utf8,
};

use crate::{AllowRemote, ConfigChoice, NpmFlags, inline_env_assignment, startup_failure};

/// Parsed `tasks` arguments, before they become a [`crate::Command`].
pub(crate) enum ParsedTasks {
    /// `tasks -h` / `tasks --help`. Does not load a manifest or change the environment.
    Help,
    /// `tasks` with no name. Does not change the process environment.
    List {
        /// Manifest selection. `--no-config` is rejected when the list runs.
        config: ConfigChoice,
    },
    /// `tasks <name> [args...]`, or a top-level shorthand that resolved to a task.
    Run {
        /// Task name. Echoing it is safe: it is an identifier or the user's token.
        name: String,
        /// Arguments forwarded as `$1`, `$2`, ... to the requested task only.
        args: Vec<String>,
        /// Manifest selection already accepted by the top-level parser.
        config: ConfigChoice,
        /// Inline `KEY=VALUE` pairs. Applied with [`Runner::env`], not `set_var`.
        env: Vec<(String, String)>,
    },
}

/// Help text for `tasks -h` / `tasks --help`.
pub(crate) fn tasks_help(prog_name: &str) -> String {
    format!(
        "\
{prog_name} tasks
List or run tasks from vael.jsonc, vael.json, or package.json.

Usage:
  {prog_name} tasks
  {prog_name} tasks <name> [args...]
  {prog_name} [KEY=VALUE...] <name> [args...]

Options:
  --config <path>      use an explicit vael.jsonc or vael.json
  --no-config          disable manifest and script discovery
  -h, --help           show this help

A reserved subcommand name runs only as `{prog_name} tasks <name>`.
Arguments after the name are `$1`, `$2`, ... on that task only.

Docs: https://vaeljs.com/cli/commands/
"
    )
}

/// Parses arguments that follow the `tasks` subcommand.
///
/// `--config` and `--no-config` are accepted before the name. Inline
/// `KEY=VALUE` pairs are accepted in that same gap, immediately before the
/// name. Everything after the name is a forwarded argument, including `--`.
/// Help does not reject unrelated runtime flags and does not apply assignments.
pub(crate) fn parse_tasks_args(
    args: &[OsString],
    mut config: ConfigChoice,
    mut env: Vec<(String, String)>,
    allow_remote: AllowRemote,
    npm: NpmFlags,
    node_compat: bool,
    node_globals: crate::NodeGlobals,
) -> Result<ParsedTasks, String> {
    let mut index = 0;
    let mut assignments_started = false;
    while let Some(arg) = args.get(index) {
        if crate::add_install_cli::is_lifecycle_switch(arg) {
            return Err(crate::add_install_cli::LIFECYCLE_POSITION.to_owned());
        }
        let Some(value) = arg.to_str() else {
            return Err("task names must be valid UTF-8".to_string());
        };
        if !assignments_started && matches!(value, "-h" | "--help") {
            if index + 1 != args.len() {
                return Err(format!("unknown option `{value}`"));
            }
            return Ok(ParsedTasks::Help);
        }
        if !assignments_started && value == "--no-config" {
            config.set_disabled()?;
            index += 1;
            continue;
        }
        if !assignments_started && value == "--config" {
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
        if !assignments_started && let Some(path) = value.strip_prefix("--config=") {
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_string());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 1;
            continue;
        }
        if !assignments_started && value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        if let Some(assignment) = inline_env_assignment(value)? {
            env.push(assignment);
            assignments_started = true;
            index += 1;
            continue;
        }
        reject_task_runtime_flags(allow_remote, npm, node_compat, node_globals)?;
        let forwarded = forward_task_args(&args[index + 1..])?;
        return Ok(ParsedTasks::Run {
            name: value.to_owned(),
            args: forwarded,
            config,
            env,
        });
    }
    if assignments_started {
        return Err("KEY=VALUE requires a task name".to_string());
    }
    reject_task_runtime_flags(allow_remote, npm, node_compat, node_globals)?;
    Ok(ParsedTasks::List { config })
}

/// Rejects runtime flags that do not change how a task runs.
pub(crate) fn reject_task_runtime_flags(
    allow_remote: AllowRemote,
    npm: NpmFlags,
    node_compat: bool,
    node_globals: crate::NodeGlobals,
) -> Result<(), String> {
    if allow_remote != AllowRemote::Unspecified
        || !node_compat
        || npm != NpmFlags::default()
        || node_globals != crate::NodeGlobals::Unspecified
    {
        return Err(
            "`tasks` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--node-globals`, `--no-node-globals`, `--no-npm`, `--no-npm-cjs`, `--frozen-lockfile`, or `--offline`"
                .to_string(),
        );
    }
    Ok(())
}

/// Converts forwarded task arguments to UTF-8 without echoing a bad value.
pub(crate) fn forward_task_args(args: &[OsString]) -> Result<Vec<String>, String> {
    args.iter()
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .ok_or_else(|| "task arguments must be valid UTF-8".to_string())
        })
        .collect()
}

/// Whether `name` is a task in the selected manifest.
///
/// `--no-config` is `Ok(false)` and does not read a file. A missing discovered
/// manifest is `Ok(false)`. A malformed manifest, or an explicit `--config`
/// that cannot be read, is an error so shorthand does not hide a bad file.
pub(crate) fn task_defined(name: &str, config: &ConfigChoice) -> Result<bool, String> {
    match config {
        ConfigChoice::Disabled => Ok(false),
        ConfigChoice::Auto => {
            let found = discover_from_cwd()?;
            Ok(found.is_some_and(|selected| selected.has(name)))
        }
        ConfigChoice::Explicit(path) => {
            let selected = load_explicit(path)?;
            Ok(selected.has(name))
        }
    }
}

/// Prints tasks from the selected manifest and exits 0, or exits 2 when no
/// manifest can be loaded. Does not change the process environment.
pub(crate) fn list_tasks(prog_name: &str, config: &ConfigChoice) -> ExitCode {
    let selected = match load_selected(config) {
        Ok(selected) => selected,
        Err(message) => return startup_failure(prog_name, &message),
    };
    let mut lines = BTreeMap::new();
    for (name, definition) in selected.tasks.iter() {
        lines.insert(
            name.as_str().to_owned(),
            list_line(name.as_str(), definition.description.as_deref()),
        );
    }
    for name in selected.scripts.keys() {
        lines
            .entry(name.clone())
            .or_insert_with(|| format!("{name}\tfrom package.json"));
    }
    let mut text = String::new();
    for line in lines.values() {
        text.push_str(line);
        text.push('\n');
    }
    if let Err(message) = write_stdout(&text) {
        return startup_failure(prog_name, &message);
    }
    ExitCode::SUCCESS
}

/// Runs `name` and its dependencies. CLI assignments are runner environment,
/// not process environment. A non-zero dependency stops the schedule.
pub(crate) fn run_tasks(
    prog_name: &str,
    config: &ConfigChoice,
    name: &str,
    args: &[String],
    env: &[(String, String)],
) -> ExitCode {
    let selected = match load_selected(config) {
        Ok(selected) => selected,
        Err(message) => return startup_failure(prog_name, &message),
    };
    if selected.tasks.get(name).is_none() {
        return run_package_script(prog_name, &selected, name, args, env);
    }
    let schedule = match selected.tasks.schedule(name) {
        Ok(schedule) => schedule,
        Err(error) => return startup_failure(prog_name, &error.to_string()),
    };
    let cwds = match resolve_cwds(&selected.dir, &selected.tasks, &schedule) {
        Ok(cwds) => cwds,
        Err(message) => return startup_failure(prog_name, &message),
    };
    let invocation = invocation_env();
    for (task_name, cwd) in schedule.iter().zip(cwds.iter()) {
        let Some(definition) = selected.tasks.get(task_name.as_str()) else {
            return startup_failure(prog_name, &format!("no task '{task_name}'"));
        };
        let task_args = if task_name.as_str() == name {
            args
        } else {
            &[]
        };
        match run_one(&definition.command, cwd, env, &invocation, task_args) {
            Ok(0) => {}
            Ok(code) => return map_script_code(prog_name, task_name.as_str(), code),
            Err(error) => {
                return startup_failure(
                    prog_name,
                    &format!("task '{task_name}' failed to start: {error}"),
                );
            }
        }
    }
    ExitCode::SUCCESS
}

struct PackageScript {
    command: String,
    dir: PathBuf,
}

struct SelectedTasks {
    dir: PathBuf,
    tasks: TaskMap,
    scripts: BTreeMap<String, PackageScript>,
}

impl SelectedTasks {
    fn has(&self, name: &str) -> bool {
        self.tasks.get(name).is_some() || self.scripts.contains_key(name)
    }
}

fn load_selected(config: &ConfigChoice) -> Result<SelectedTasks, String> {
    match config {
        ConfigChoice::Disabled => {
            Err("`--no-config` disables vael.jsonc and vael.json discovery".to_string())
        }
        ConfigChoice::Explicit(path) => load_explicit(path),
        ConfigChoice::Auto => discover_from_cwd()?
            .ok_or_else(|| "no vael.jsonc found and no vael.json found".to_string()),
    }
}

fn discover_from_cwd() -> Result<Option<SelectedTasks>, String> {
    let cwd =
        std::env::current_dir().map_err(|_| "cannot resolve the working directory".to_string())?;
    let discovered =
        discover_manifest(&cwd, None).map_err(|error| format!("cannot load manifest: {error}"))?;
    let scripts = discover_package_scripts(&cwd)?;
    match discovered {
        Some(discovered) => Ok(Some(SelectedTasks {
            scripts: without_task_names(&discovered.manifest.tasks, scripts),
            dir: discovered.dir,
            tasks: discovered.manifest.tasks,
        })),
        None if scripts.is_empty() => Ok(None),
        None => {
            let Some(dir) = scripts.values().next().map(|script| script.dir.clone()) else {
                return Ok(None);
            };
            Ok(Some(SelectedTasks {
                dir,
                tasks: TaskMap::default(),
                scripts,
            }))
        }
    }
}

fn load_explicit(path: &Path) -> Result<SelectedTasks, String> {
    crate::require_manifest_file_name(path)?;
    let manifest =
        Manifest::from_path(path).map_err(|error| format!("cannot load manifest: {error}"))?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir = std::fs::canonicalize(parent)
        .map_err(|_| "cannot resolve the manifest directory".to_string())?;
    // The explicit file is the vael task source. A sibling package.json can
    // still supply names that file does not define.
    let scripts = read_package_scripts_if_present(&dir.join("package.json"), &dir)?;
    Ok(SelectedTasks {
        scripts: without_task_names(&manifest.tasks, scripts),
        dir,
        tasks: manifest.tasks,
    })
}

fn resolve_cwds(
    manifest_dir: &Path,
    tasks: &TaskMap,
    schedule: &[TaskName],
) -> Result<Vec<PathBuf>, String> {
    let root = std::fs::canonicalize(manifest_dir)
        .map_err(|_| "cannot resolve the manifest directory".to_string())?;
    let mut cwds = Vec::with_capacity(schedule.len());
    for name in schedule {
        let Some(definition) = tasks.get(name.as_str()) else {
            return Err(format!("no task '{name}'"));
        };
        let cwd = match &definition.cwd {
            None => root.clone(),
            Some(relative) => resolve_explicit_cwd(&root, relative)?,
        };
        cwds.push(cwd);
    }
    Ok(cwds)
}

fn resolve_explicit_cwd(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let joined = root.join(relative);
    let symlink_meta = std::fs::symlink_metadata(&joined)
        .map_err(|_| "task cwd is not a directory inside the manifest directory".to_string())?;
    let is_dir = if symlink_meta.file_type().is_symlink() {
        std::fs::metadata(&joined).is_ok_and(|meta| meta.is_dir())
    } else {
        symlink_meta.is_dir()
    };
    if !is_dir {
        return Err("task cwd is not a directory inside the manifest directory".to_string());
    }
    let canonical = std::fs::canonicalize(&joined)
        .map_err(|_| "task cwd escapes the manifest directory".to_string())?;
    if !canonical.starts_with(root) || canonical == root {
        return Err("task cwd escapes the manifest directory".to_string());
    }
    Ok(canonical)
}

struct InvocationEnv {
    path: Option<String>,
    vael_bin: Option<String>,
}

fn invocation_env() -> InvocationEnv {
    match std::env::var_os("VAEL_BIN") {
        Some(value) if !value.is_empty() && !os_contains_nul(&value) => InvocationEnv {
            path: prepended_path(Path::new(&value)),
            vael_bin: None,
        },
        Some(value) if os_contains_nul(&value) => InvocationEnv {
            path: None,
            vael_bin: None,
        },
        _ => match std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
        {
            Some(dir) if !dir.as_os_str().is_empty() => InvocationEnv {
                path: prepended_path(&dir),
                vael_bin: dir.to_str().map(str::to_owned),
            },
            _ => InvocationEnv {
                path: None,
                vael_bin: None,
            },
        },
    }
}

fn prepended_path(dir: &Path) -> Option<String> {
    let existing = std::env::var_os("PATH");
    let mut entries: Vec<PathBuf> = existing
        .as_deref()
        .map(|value| std::env::split_paths(value).collect())
        .unwrap_or_default();
    if entries.first().is_none_or(|first| first != dir) {
        entries.insert(0, dir.to_path_buf());
    }
    std::env::join_paths(&entries)
        .ok()
        .and_then(|joined| joined.into_string().ok())
}

fn os_contains_nul(value: &OsStr) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        value.as_bytes().contains(&0)
    }
    #[cfg(not(unix))]
    {
        value.to_str().is_some_and(|text| text.contains('\0'))
    }
}

fn run_one(
    command: &str,
    cwd: &Path,
    env: &[(String, String)],
    invocation: &InvocationEnv,
    args: &[String],
) -> Result<i32, neotales_exec_script::Error> {
    let mut runner = Runner::new()
        .current_dir(cwd)
        .templates(false)
        .fail_fast(true);
    for (key, value) in env {
        runner = runner.env(key, value);
    }
    if let Some(path) = &invocation.path {
        runner = runner.env("PATH", path);
    }
    if let Some(bin) = &invocation.vael_bin {
        runner = runner.env("VAEL_BIN", bin);
    }
    if !args.is_empty() {
        runner = runner.args(args.iter().cloned());
    }
    // `run` inherits stdio. `output` would capture and must not be used.
    runner.run(command).map(|script| script.code)
}

fn map_script_code(prog_name: &str, name: &str, code: i32) -> ExitCode {
    if (1..=255).contains(&code) {
        return ExitCode::from(code as u8);
    }
    eprintln!("{prog_name}: task '{name}' exited with code {code}");
    ExitCode::from(1)
}

fn run_package_script(
    prog_name: &str,
    selected: &SelectedTasks,
    name: &str,
    args: &[String],
    env: &[(String, String)],
) -> ExitCode {
    let Some(script) = selected.scripts.get(name) else {
        return startup_failure(prog_name, &format!("no task '{name}'"));
    };
    match run_one(&script.command, &script.dir, env, &invocation_env(), args) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => map_script_code(prog_name, name, code),
        Err(error) => startup_failure(
            prog_name,
            &format!("task '{name}' failed to start: {error}"),
        ),
    }
}

fn without_task_names(
    tasks: &TaskMap,
    mut scripts: BTreeMap<String, PackageScript>,
) -> BTreeMap<String, PackageScript> {
    scripts.retain(|name, _| tasks.get(name).is_none());
    scripts
}

/// Maximum bytes accepted from one `package.json` before script extraction.
const MAX_PACKAGE_JSON_BYTES: usize = 1024 * 1024;
const MAX_PACKAGE_SCRIPTS: usize = 256;
const MAX_SCRIPT_NAME_BYTES: usize = 256;
const PACKAGE_JSON_NOT_REGULAR: &str = "package.json is not a regular file";
const PACKAGE_JSON_UNREADABLE: &str = "cannot read package.json";
const PACKAGE_JSON_INVALID_JSON: &str = "package.json is not valid JSON";
const PACKAGE_JSON_SCRIPTS_TYPE: &str = "package.json scripts field is invalid";
const PACKAGE_JSON_SCRIPTS_INVALID: &str = "package.json scripts are invalid";

fn package_json_too_large() -> String {
    format!("package.json is over the {MAX_PACKAGE_JSON_BYTES}-byte (1 MiB) limit")
}

fn package_json_read_error(error: std::io::Error) -> String {
    match error.kind() {
        ErrorKind::FileTooLarge => package_json_too_large(),
        ErrorKind::InvalidInput => PACKAGE_JSON_NOT_REGULAR.to_string(),
        _ => PACKAGE_JSON_UNREADABLE.to_string(),
    }
}

/// Walks upward from `start` for the nearest `package.json` `"scripts"` map.
///
/// An absent file is an empty map. A present file that is a symlink, a
/// directory, not strict JSON, or over the size cap fails closed and is not
/// replaced by a parent. Lifecycle hook names are included; nothing here runs them.
fn discover_package_scripts(start: &Path) -> Result<BTreeMap<String, PackageScript>, String> {
    let mut current = std::fs::canonicalize(start)
        .map_err(|_| "cannot resolve the working directory".to_string())?;
    let mut visited = HashSet::new();
    for _ in 0..MAX_DISCOVERY_DEPTH {
        if !visited.insert(current.clone()) {
            break;
        }
        let candidate = current.join("package.json");
        match std::fs::symlink_metadata(&candidate) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                return Err(PACKAGE_JSON_NOT_REGULAR.to_string());
            }
            Ok(_) => return read_package_scripts(&candidate, &current),
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(PACKAGE_JSON_UNREADABLE.to_string()),
        }
        let Some(parent) = current.parent() else {
            break;
        };
        if parent == current {
            break;
        }
        current = parent.to_path_buf();
    }
    Ok(BTreeMap::new())
}

fn read_package_scripts_if_present(
    path: &Path,
    dir: &Path,
) -> Result<BTreeMap<String, PackageScript>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err(PACKAGE_JSON_NOT_REGULAR.to_string())
        }
        Ok(_) => read_package_scripts(path, dir),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(_) => Err(PACKAGE_JSON_UNREADABLE.to_string()),
    }
}

fn read_package_scripts(
    path: &Path,
    dir: &Path,
) -> Result<BTreeMap<String, PackageScript>, String> {
    let text = read_regular_utf8(path, MAX_PACKAGE_JSON_BYTES).map_err(package_json_read_error)?;
    parse_package_scripts(&text, dir)
}

fn parse_package_scripts(
    text: &str,
    dir: &Path,
) -> Result<BTreeMap<String, PackageScript>, String> {
    // npm `package.json` is strict JSON. Comments and trailing commas are not scripts.
    let value = serde_json::from_str::<serde_json::Value>(text)
        .map_err(|_| PACKAGE_JSON_INVALID_JSON.to_string())?;
    let Some(root) = value.as_object() else {
        return Err(PACKAGE_JSON_INVALID_JSON.to_string());
    };
    let Some(scripts) = root.get("scripts") else {
        return Ok(BTreeMap::new());
    };
    let Some(scripts) = scripts.as_object() else {
        return Err(PACKAGE_JSON_SCRIPTS_TYPE.to_string());
    };
    if scripts.len() > MAX_PACKAGE_SCRIPTS {
        return Err(PACKAGE_JSON_SCRIPTS_INVALID.to_string());
    }
    let mut out = BTreeMap::new();
    for (name, value) in scripts {
        let Some(command) = value.as_str() else {
            return Err(PACKAGE_JSON_SCRIPTS_TYPE.to_string());
        };
        if !valid_script_name(name) || !valid_script_command(command) {
            return Err(PACKAGE_JSON_SCRIPTS_INVALID.to_string());
        }
        out.insert(
            name.clone(),
            PackageScript {
                command: command.to_owned(),
                dir: dir.to_path_buf(),
            },
        );
    }
    Ok(out)
}

fn valid_script_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SCRIPT_NAME_BYTES
        && !name.starts_with('-')
        && !name.contains('/')
        && !name.contains('\\')
        && !name
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

fn valid_script_command(command: &str) -> bool {
    !command.trim().is_empty()
        && command.len() <= MAX_TASK_COMMAND_BYTES
        && !command
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
}

fn list_line(name: &str, description: Option<&str>) -> String {
    let Some(description) = description else {
        return name.to_owned();
    };
    let sanitized: String = description
        .chars()
        .map(|character| match character {
            '\t' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect();
    if sanitized.is_empty() {
        name.to_owned()
    } else {
        format!("{name}\t{sanitized}")
    }
}

fn write_stdout(text: &str) -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(format!("cannot write tasks to stdout: {error}")),
    }
}
