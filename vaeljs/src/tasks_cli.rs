//! `tasks` listing and execution for top-level shorthand and the `tasks` subcommand.
//!
//! `vaeljs-manifest` owns the schema and [`TaskMap::schedule`]. This module
//! selects the manifest, checks that every task cwd stays inside that
//! directory, and runs the schedule with [`Runner::run`]. Templates stay off,
//! and appended arguments must round-trip through the parser as literal words.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use neotales_exec_script::{
    Block, CommandExpr, Condition, Error as ScriptError, ForSource, List, Node, Pipeline, Redirect,
    Runner, Script, Word, WordPart,
};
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
        /// Arguments forwarded to the requested task only.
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
  {prog_name} tasks [run] <name> [args...]
  {prog_name} [KEY=VALUE...] <name> [args...]

Options:
  --config <path>      use an explicit vael.jsonc or vael.json
  --no-config          disable manifest and script discovery
  -h, --help           show this help

A reserved subcommand name runs only through `{prog_name} tasks`.
`tasks run <name>` is an alias for `tasks <name>` unless a task named `run` exists.
Place options before `run` or the task name:
  {prog_name} tasks --config vael.json run MODE=prod build --watch

Arguments after the name are appended literally to the task's last command.
If the task references `$1`, `$2`, ... explicitly, arguments are bound instead
of appended. Tasks ending in an assignment-only statement or compound block
(`( ... )`, `if`, `try`, `switch`) need explicit positional references to receive
extra arguments. Dependencies receive no arguments.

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
            "`tasks` does not accept `--allow-remote`, `--no-allow-remote`, `--no-node-compat`, `--node-globals`, `--no-node-globals`, `--no-npm`, `--no-npm-cjs`, `--no-peer`, `--frozen-lockfile`, `--offline`, or `--allow-native`"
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
        Ok(Some(selected)) => selected,
        Ok(None) => return startup_failure(prog_name, NO_TASK_MANIFEST),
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
    from_subcommand: bool,
) -> ExitCode {
    let selected = match load_selected(config) {
        Ok(selected) => selected,
        Err(message) => return startup_failure(prog_name, &message),
    };
    if from_subcommand && name == "run" && selected.as_ref().is_none_or(|tasks| !tasks.has("run")) {
        if matches!(args, [help] if matches!(help.as_str(), "-h" | "--help")) {
            return match write_stdout(&tasks_help(prog_name)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => startup_failure(prog_name, &message),
            };
        }
        let mut merged_env = env.to_vec();
        let (name, args) = match parse_run_alias(args, &mut merged_env) {
            Ok(target) => target,
            Err(message) => return startup_failure(prog_name, &message),
        };
        return match selected {
            Some(selected) => run_selected_task(prog_name, &selected, name, args, &merged_env),
            None => startup_failure(prog_name, &format!("no task '{name}'")),
        };
    }
    match selected {
        Some(selected) => run_selected_task(prog_name, &selected, name, args, env),
        None => startup_failure(prog_name, NO_TASK_MANIFEST),
    }
}

fn parse_run_alias<'a>(
    args: &'a [String],
    env: &mut Vec<(String, String)>,
) -> Result<(&'a str, &'a [String]), String> {
    if args.is_empty() {
        return Err("no task 'run'".to_owned());
    }
    let mut remaining = args;
    while let Some((token, rest)) = remaining.split_first() {
        if token.starts_with('-') {
            let option = token.split('=').next().unwrap_or(token);
            return Err(format!("unknown option `{option}`"));
        }
        if token.is_empty() {
            return Err("task name must not be empty".to_owned());
        }
        if let Some(assignment) = inline_env_assignment(token)? {
            env.push(assignment);
            remaining = rest;
        } else {
            return Ok((token, rest));
        }
    }
    Err("KEY=VALUE requires a task name".to_owned())
}

fn run_selected_task(
    prog_name: &str,
    selected: &SelectedTasks,
    name: &str,
    args: &[String],
    env: &[(String, String)],
) -> ExitCode {
    let Some(target) = selected.tasks.get(name) else {
        return run_package_script(prog_name, selected, name, args, env);
    };
    let schedule = match selected.tasks.schedule(name) {
        Ok(schedule) => schedule,
        Err(error) => return startup_failure(prog_name, &error.to_string()),
    };
    let cwds = match resolve_cwds(&selected.dir, &selected.tasks, &schedule) {
        Ok(cwds) => cwds,
        Err(message) => return startup_failure(prog_name, &message),
    };
    // Reject invalid target arguments before any dependency can run.
    let target_command = match prepare_task_command(&target.command, args) {
        Ok(command) => command,
        Err(error) => return task_start_failure(prog_name, name, &error),
    };
    let invocation = invocation_env();
    for (task_name, cwd) in schedule.iter().zip(cwds.iter()) {
        let Some(definition) = selected.tasks.get(task_name.as_str()) else {
            return startup_failure(prog_name, &format!("no task '{task_name}'"));
        };
        let dependency_command = PreparedTaskCommand::Direct(&definition.command);
        let command = if task_name.as_str() == name {
            &target_command
        } else {
            &dependency_command
        };
        match run_one(command, cwd, env, &invocation) {
            Ok(0) => {}
            Ok(code) => return map_script_code(prog_name, task_name.as_str(), code),
            Err(error) => {
                return task_start_failure(prog_name, task_name.as_str(), &error);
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

const NO_TASK_MANIFEST: &str = "no vael.jsonc found and no vael.json found";

fn load_selected(config: &ConfigChoice) -> Result<Option<SelectedTasks>, String> {
    match config {
        ConfigChoice::Disabled => {
            Err("`--no-config` disables vael.jsonc and vael.json discovery".to_string())
        }
        ConfigChoice::Explicit(path) => load_explicit(path).map(Some),
        ConfigChoice::Auto => discover_from_cwd(),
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

#[derive(Debug, PartialEq, Eq)]
enum PreparedTaskCommand<'a> {
    Direct(&'a str),
    Positional {
        command: &'a str,
        args: &'a [String],
    },
    Appended(String),
}

fn run_one(
    prepared: &PreparedTaskCommand<'_>,
    cwd: &Path,
    env: &[(String, String)],
    invocation: &InvocationEnv,
) -> Result<i32, String> {
    // neotales-exec-script 0.1.2 removed template rendering from `Runner`
    // entirely (no `templates()` builder, no `Error::Template`), so task
    // commands are never template-expanded now.
    let mut runner = Runner::new().current_dir(cwd).fail_fast(true);
    for (key, value) in env {
        runner = runner.env(key, value);
    }
    if let Some(path) = &invocation.path {
        runner = runner.env("PATH", path);
    }
    if let Some(bin) = &invocation.vael_bin {
        runner = runner.env("VAEL_BIN", bin);
    }
    let command = match prepared {
        PreparedTaskCommand::Direct(command) => *command,
        PreparedTaskCommand::Positional { command, args } => {
            runner = runner.args(args.iter().cloned());
            *command
        }
        PreparedTaskCommand::Appended(command) => command,
    };
    // `run` inherits stdio. `output` would capture and must not be used.
    runner
        .run(command)
        .map(|script| script.code)
        .map_err(task_runner_error)
}

fn task_runner_error(error: ScriptError) -> String {
    // Keep expanded runtime operands redacted. The parser can also echo the
    // raw source token for an invalid catch exit code.
    match error {
        ScriptError::Parse {
            line,
            column,
            message,
        } => {
            let message = if message.starts_with("invalid exit code '") {
                "invalid exit code after 'catch'"
            } else {
                &message
            };
            format!("parse error at {line}:{column}: {message}")
        }
        ScriptError::Env(_) => "environment expansion failed".to_owned(),
        ScriptError::Exec(_) => "external command failed".to_owned(),
        ScriptError::Io { source, .. } => format!("I/O error: {}", source.kind()),
        ScriptError::Builtin { name, .. } => format!("{name}: builtin command failed"),
        _ => "script runner error".to_owned(),
    }
}

fn task_start_failure(prog_name: &str, name: &str, error: &str) -> ExitCode {
    startup_failure(
        prog_name,
        &format!("task '{name}' failed to start: {error}"),
    )
}

const CANNOT_APPEND_ARGS: &str =
    "cannot append extra arguments to this task command; reference `$1` or `$2` explicitly";

/// Appends only when the parser confirms that the sole AST change is an exact
/// suffix of literal words on a final command that already has a program word.
fn prepare_task_command<'a>(
    command: &'a str,
    args: &'a [String],
) -> Result<PreparedTaskCommand<'a>, String> {
    if args.is_empty() {
        return Ok(PreparedTaskCommand::Direct(command));
    }
    if args.iter().any(|arg| arg.contains('\0')) {
        return Err("task arguments must not contain NUL bytes".to_owned());
    }
    let expected = Script::parse(command).map_err(task_runner_error)?;
    if script_uses_positionals(&expected) {
        return Ok(PreparedTaskCommand::Positional { command, args });
    }
    let base = without_command_suffix(command, &expected);
    let final_command = trailing_command(&expected).ok_or_else(|| CANNOT_APPEND_ARGS.to_owned())?;
    if final_command.words.iter().all(is_assignment_word) {
        return Err(CANNOT_APPEND_ARGS.to_owned());
    }
    let mut composed = base.to_owned();
    for arg in args {
        composed.push_str(" '");
        composed.push_str(&arg.replace('\'', "'\\''"));
        composed.push('\'');
    }
    // neotales-exec-script 0.1.2 encapsulates `Script`/`Word` (no mutable
    // AST access and no public `Word` constructor), so the round-trip check
    // compares word parts read-only: the trailing command must keep its
    // original words verbatim followed by exactly the appended literals.
    let Ok(actual) = Script::parse(&composed) else {
        return Err(CANNOT_APPEND_ARGS.to_owned());
    };
    let Some(actual_final) = trailing_command(&actual) else {
        return Err(CANNOT_APPEND_ARGS.to_owned());
    };
    let original_words = &final_command.words;
    let appended_ok = actual_final.words.len() == original_words.len() + args.len()
        && actual_final.words[..original_words.len()]
            .iter()
            .zip(original_words)
            .all(|(actual_word, original_word)| actual_word.parts == original_word.parts)
        && actual_final.words[original_words.len()..]
            .iter()
            .zip(args)
            .all(|(word, arg)| word.parts == [WordPart::Literal(arg.clone())]);
    if appended_ok {
        Ok(PreparedTaskCommand::Appended(composed))
    } else {
        Err(CANNOT_APPEND_ARGS.to_owned())
    }
}

/// Mirrors `neotales-exec-script` alpha.6: leading assignments are classified
/// before expansion, using only the first expandable part. A literal first
/// part, or an expansion that merely produces `KEY=VALUE`, is not stripped.
fn is_assignment_word(word: &Word) -> bool {
    let Some(WordPart::Expandable(text)) = word.parts.first() else {
        return false;
    };
    let Some((name, _)) = text.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn trailing_command(script: &Script) -> Option<&CommandExpr> {
    let list = script.statements().last()?;
    let pipeline = match list.rest.last() {
        Some((_, pipeline)) => pipeline,
        None => &list.first,
    };
    match pipeline.stages.last()? {
        Node::Command(command) => Some(command),
        _ => None,
    }
}

fn without_command_suffix<'a>(mut source: &'a str, original: &Script) -> &'a str {
    let same_script = |prefix: &str| Script::parse(prefix).is_ok_and(|ast| ast == *original);
    loop {
        // These are candidates, not a second lexer. AST equality also protects
        // escaped whitespace, literal hashes, and semicolons inside words.
        let trim_start = source.trim_end_matches([' ', '\t', '\r', '\n', ';']).len();
        if let Some(end) = (trim_start..source.len()).find(|&end| same_script(&source[..end])) {
            source = &source[..end];
        }
        let line_start = source.rfind('\n').map_or(0, |end| end + 1);
        let comment = source[line_start..]
            .match_indices('#')
            .map(|(offset, _)| line_start + offset)
            .find(|&end| same_script(&source[..end]));
        match comment {
            Some(end) => source = &source[..end],
            None => return source,
        }
    }
}

fn script_uses_positionals(script: &Script) -> bool {
    script.statements().iter().any(list_uses_positionals)
}

/// `Block` is the nested-body type in neotales-exec-script 0.1.2 (group,
/// branch, loop, and substitution bodies); `Script` only wraps the
/// top-level block behind `statements()`.
fn block_uses_positionals(block: &Block) -> bool {
    block.statements().iter().any(list_uses_positionals)
}

fn list_uses_positionals(list: &List) -> bool {
    pipeline_uses_positionals(&list.first)
        || list
            .rest
            .iter()
            .any(|(_, pipeline)| pipeline_uses_positionals(pipeline))
}

fn pipeline_uses_positionals(pipeline: &Pipeline) -> bool {
    pipeline.stages.iter().any(|stage| match stage {
        Node::Command(command) => {
            command.words.iter().any(word_uses_positionals)
                || redirects_use_positionals(&command.redirects)
        }
        Node::Group { script, redirects } => {
            block_uses_positionals(script) || redirects_use_positionals(redirects)
        }
        Node::If(expr) => {
            expr.branches.iter().any(|branch| {
                condition_uses_positionals(&branch.condition)
                    || block_uses_positionals(&branch.body)
            }) || expr
                .else_branch
                .as_ref()
                .is_some_and(block_uses_positionals)
                || redirects_use_positionals(&expr.redirects)
        }
        Node::Try(expr) => {
            block_uses_positionals(&expr.body)
                || expr
                    .catches
                    .iter()
                    .any(|arm| block_uses_positionals(&arm.body))
                || redirects_use_positionals(&expr.redirects)
        }
        Node::Switch(expr) => {
            word_uses_positionals(&expr.subject)
                || expr.arms.iter().any(|arm| {
                    arm.labels.iter().any(word_uses_positionals)
                        || block_uses_positionals(&arm.body)
                })
                || redirects_use_positionals(&expr.redirects)
        }
        // `for`/`while`/`continue` are new in neotales-exec-script 0.1.2.
        Node::For(expr) => {
            block_uses_positionals(&expr.body)
                || (match &expr.source {
                    ForSource::Words(words) => words.iter().any(word_uses_positionals),
                    ForSource::Range { .. } => false,
                    ForSource::LinesCommand(block) => block_uses_positionals(block),
                    ForSource::LinesFile(word) | ForSource::Glob(word) => {
                        word_uses_positionals(word)
                    }
                    _ => true,
                })
                || redirects_use_positionals(&expr.redirects)
        }
        Node::While(expr) => {
            condition_uses_positionals(&expr.condition)
                || block_uses_positionals(&expr.body)
                || redirects_use_positionals(&expr.redirects)
        }
        Node::Break | Node::Continue => false,
        // `Node` is `#[non_exhaustive]`; unknown stages conservatively
        // count as positional-using so appended args route through
        // `Runner::args` instead of source composition.
        _ => true,
    })
}

fn condition_uses_positionals(condition: &Condition) -> bool {
    match condition {
        Condition::Bool(_) => false,
        Condition::Compare { left, right, .. } => {
            word_uses_positionals(left) || word_uses_positionals(right)
        }
        Condition::Test { operand, .. } => word_uses_positionals(operand),
        Condition::Not(inner) => condition_uses_positionals(inner),
        Condition::And(left, right) | Condition::Or(left, right) => {
            condition_uses_positionals(left) || condition_uses_positionals(right)
        }
        Condition::Command(pipeline) => pipeline_uses_positionals(pipeline),
        _ => true,
    }
}

fn redirects_use_positionals(redirects: &[Redirect]) -> bool {
    redirects.iter().any(|redirect| match redirect {
        Redirect::StdoutCreate(word)
        | Redirect::StdoutAppend(word)
        | Redirect::StderrCreate(word)
        | Redirect::StderrAppend(word)
        | Redirect::StdinFile(word)
        | Redirect::BothCreate(word)
        | Redirect::BothAppend(word)
        | Redirect::HereString(word)
        | Redirect::HereDoc(word) => word_uses_positionals(word),
        Redirect::StdinCommand(script) => block_uses_positionals(script),
        Redirect::StderrToStdout | Redirect::StdoutToStderr => false,
        _ => true,
    })
}

fn word_uses_positionals(word: &Word) -> bool {
    word.parts.iter().any(|part| match part {
        WordPart::Literal(_) => false,
        WordPart::Expandable(text) => expansion_uses_positionals(text),
        WordPart::CommandSubst(script) => block_uses_positionals(script),
        // `$@` is positional by definition; arithmetic parts are treated
        // conservatively (they may embed positional expansions).
        WordPart::AllArgs => true,
        WordPart::Arithmetic(_) => true,
        _ => true,
    })
}

/// Mirrors the dollar scanner in `neotales-env`, without expanding
/// values, accessing the environment, or performing assignments.
fn expansion_uses_positionals(mut text: &str) -> bool {
    while let Some(dollar) = text.find('$') {
        let escaped = text[..dollar].ends_with('\\');
        text = &text[dollar + 1..];
        if escaped {
            continue;
        }
        if let Some(rest) = text.strip_prefix('$') {
            text = rest;
        } else if let Some(braced) = text.strip_prefix('{') {
            let mut depth = 0;
            let end = braced.char_indices().find_map(|(index, ch)| match ch {
                '}' if depth == 0 => Some(index),
                '}' => {
                    depth -= 1;
                    None
                }
                '{' => {
                    depth += 1;
                    None
                }
                _ => None,
            });
            let Some(end) = end else {
                return false;
            };
            if braced_uses_positionals(&braced[..end]) {
                return true;
            }
            text = &braced[end + 1..];
        } else if text.starts_with('#') {
            // `$#` expands to the positional argument count in
            // `neotales-exec-script` 0.1.2 (including inside arithmetic,
            // handled conservatively as `WordPart::Arithmetic`).
            return true;
        } else {
            let end = text
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .unwrap_or(text.len());
            if text[..end].parse::<usize>().is_ok_and(|index| index > 0) {
                return true;
            }
            text = &text[end..];
        }
    }
    false
}

fn braced_uses_positionals(token: &str) -> bool {
    // Operator priority is significant (not just the first colon).
    let (name, operand, operator) = [":-", ":=", ":?", ":"]
        .into_iter()
        .find_map(|op| {
            token
                .split_once(op)
                .map(|(name, operand)| (name, operand, op))
        })
        .map_or((token, "", ""), |(name, operand, op)| {
            if name.is_empty() {
                (operand, "", op)
            } else {
                (name, operand, op)
            }
        });
    if name == "#" {
        // `${#}` conservatively tracks `$#` (argument count).
        return true;
    }
    match name.parse::<usize>() {
        Ok(index) => index > 0, // Numeric references do not expand their fallback.
        Err(_) => {
            let mut chars = name.chars();
            // The runner stores named `:=` operands verbatim and reads them
            // back. Only the default operators can expand a nonempty operand.
            matches!(operator, ":-" | ":")
                && chars
                    .next()
                    .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
                && chars.all(|ch| ch.is_alphanumeric() || ch == '_')
                && expansion_uses_positionals(operand)
        }
    }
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
    let command = match prepare_task_command(&script.command, args) {
        Ok(command) => command,
        Err(error) => return task_start_failure(prog_name, name, &error),
    };
    match run_one(&command, &script.dir, env, &invocation_env()) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => map_script_code(prog_name, name, code),
        Err(error) => task_start_failure(prog_name, name, &error),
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

#[cfg(test)]
mod tests {
    use super::*;

    // Parser boundary: distinguish positional lookups from other dollar syntax.
    #[test]
    fn positional_scanner_matches_expansion_tokens() {
        for text in [
            "$1",
            "$12/path",
            "$$$2",
            "${01}",
            "${+1}",
            "${2:-default}",
            "${2:=default}",
            "${2:?message}",
            "${MISSING:-$1}",
            "${MISSING:$1}",
            "${MISSING:-${MISSING:$1}}",
            "$#",
            "${#}",
            "${MISSING:-$#}",
            "count=$#",
        ] {
            assert!(expansion_uses_positionals(text), "{text}");
        }
        for text in [
            "$0",
            r"\$#",
            "${0:-$1}",
            "$$1",
            r"\$1",
            "$1abc",
            "$1_2",
            "$1é",
            "${NAME:?$1}",
            "${NAME:=$1}",
            "${NAME:-$$1}",
            "${NAME:-$1",
            "$184467440737095516160",
        ] {
            assert!(!expansion_uses_positionals(text), "{text}");
        }
    }

    // Parser boundary: every AST branch must participate, including branches
    // not taken at runtime and substitutions that are not command arguments.
    #[test]
    fn positional_scanner_walks_nested_ast() {
        let args = ["arg".into()];
        for source in [
            "echo $1; echo last",
            "echo a | echo $1 && echo last",
            "(echo $1) | echo last",
            "(echo ok) > $1",
            "echo ok 2>> $1",
            "cat < (echo $1)",
            "echo \"$(echo $(echo $1))\"",
            "if ! -z $1 && false || true { echo ok; }",
            "if x == $1 { echo ok; }",
            "if echo $1 | cat { echo ok; }",
            "if false { echo $1; }",
            "if false { echo a; } elseif false { echo $1; } else { echo b; }",
            "if true { echo ok; } else { echo $1; }",
            "try { echo $1; } catch { echo ok; }",
            "try { echo ok; } catch 2 { echo $1; }",
            "switch ($1) { case ok: echo a; }",
            "switch (ok) { case $1: echo a; }",
            "switch (ok) { default: echo $1; }",
        ] {
            let ast = Script::parse(source).unwrap_or_else(|error| panic!("{source}: {error}"));
            assert!(script_uses_positionals(&ast), "{source}");
            assert_eq!(
                prepare_task_command(source, &args),
                Ok(PreparedTaskCommand::Positional {
                    command: source,
                    args: &args
                }),
                "{source}"
            );
        }
    }

    // Parser boundary: compare exact source at quote, comment and separator edges.
    #[test]
    fn command_composition_preserves_lexical_boundaries() {
        let args = ["it's".into(), "".into(), "a\nb".into()];
        for (source, base) in [
            (
                "echo a; \t\r\n # comment\n # second # comment\n ;\n",
                "echo a",
            ),
            ("echo a#word # comment $1", "echo a#word"),
            ("echo '# quoted' # trailing", "echo '# quoted'"),
            ("echo '#; \n' # trailing", "echo '#; \n'"),
            (r"echo \$1", r"echo \$1"),
            ("echo '$1'", "echo '$1'"),
            ("echo $$1", "echo $$1"),
            ("echo $0", "echo $0"),
            ("'MODE=dev'", "'MODE=dev'"),
            ("MODE'='dev", "MODE'='dev"),
            ("$PROGRAM", "$PROGRAM"),
            ("echo a > out.txt;", "echo a > out.txt"),
            ("echo a | cat && echo b\n", "echo a | cat && echo b"),
        ] {
            let expected = format!("{base} 'it'\\''s' '' 'a\nb'");
            assert_eq!(
                prepare_task_command(source, &args),
                Ok(PreparedTaskCommand::Appended(expected)),
                "{source}"
            );
        }
    }

    // Parser boundary: invalid source, unsupported shapes and argv that
    // cannot cross the process boundary never get composed.
    #[test]
    fn command_composition_refuses_unverifiable_source() {
        let args = ["arg".into()];
        for source in [
            "(echo ok)",
            "if true { echo ok; }",
            "MODE=dev",
            "A=1 B=$MODE",
            r#"MODE="dev""#,
            r#""MODE=dev""#,
            "echo ok | MODE=dev",
            "# only a comment",
            "echo a\\",
        ] {
            assert_eq!(
                prepare_task_command(source, &args),
                Err(CANNOT_APPEND_ARGS.into()),
                "{source}"
            );
        }
        assert_eq!(
            prepare_task_command("echo '", &args),
            Err("parse error at 1:6: unterminated single-quoted string".into())
        );
        assert_eq!(
            prepare_task_command("try { echo ok; } catch redact-me { echo ok; }", &args),
            Err("parse error at 1:24: invalid exit code after 'catch'".into())
        );
        assert_eq!(
            prepare_task_command("(echo ok)", &[]),
            Ok(PreparedTaskCommand::Direct("(echo ok)"))
        );
        for source in ["echo ok", "echo $1"] {
            assert_eq!(
                prepare_task_command(source, &["bad\0arg".into()]),
                Err("task arguments must not contain NUL bytes".into())
            );
        }
    }
}
