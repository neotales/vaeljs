//! Task names, definitions, and dependency scheduling for `vael.jsonc`.
//!
//! This module validates the `tasks` object and orders a task with its
//! dependencies. It does not spawn a process, read the filesystem, or expand a
//! command. Execution belongs to the `vjs` and `vjs-lite` binaries.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::Value;

use crate::Error;
use crate::specifier::is_windows_drive_path;

/// Maximum number of tasks in one manifest.
pub const MAX_TASKS: usize = 256;
/// Maximum task-name length in bytes.
pub const MAX_TASK_NAME_BYTES: usize = 64;
/// Maximum task-command length in bytes.
pub const MAX_TASK_COMMAND_BYTES: usize = 4096;
/// Maximum task-description length in bytes.
pub const MAX_TASK_DESCRIPTION_BYTES: usize = 4096;
/// Maximum dependencies declared by one task.
pub const MAX_TASK_DEPENDENCIES: usize = 32;
/// Maximum explicit task `cwd` length in bytes.
pub const MAX_TASK_CWD_BYTES: usize = 1024;

/// A validated task name.
///
/// Names are 1 to 64 bytes. The first byte is an ASCII letter, digit, or `_`.
/// Every byte is an ASCII letter, digit, `_`, `:`, or `-`. Reserved words such
/// as `test` are legal names; the CLI decides whether they are shorthand.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskName(String);

impl TaskName {
    /// Returns the name as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Validates `raw` as a task name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidField`] on field `tasks` when `raw` is empty,
    /// longer than [`MAX_TASK_NAME_BYTES`], or outside the name grammar. The
    /// reason does not echo `raw`.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        validate_task_name(raw)?;
        Ok(Self(raw.to_owned()))
    }
}

impl fmt::Display for TaskName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for TaskName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for TaskName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// One task declared in `vael.jsonc`.
///
/// `command` is stored as written, including leading or trailing whitespace,
/// after the trimmed text has been checked as non-empty. `description` is list
/// text only and is not passed to a runner. `dependencies` names other tasks;
/// those targets do not have to exist until a schedule is built. `cwd` is a
/// relative path; existence and symlink containment are checked by the binary
/// that runs the task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDefinition {
    /// The command text, stored untrimmed.
    pub command: String,
    /// Optional one-line summary shown by `vjs tasks`.
    pub description: Option<String>,
    /// Dependency names in declaration order.
    pub dependencies: Vec<TaskName>,
    /// Optional relative working directory.
    pub cwd: Option<String>,
}

/// The `tasks` object, ordered by task name.
///
/// An omitted `tasks` key and `"tasks": {}` are both an empty map. Scheduling
/// does not run during [`crate::Manifest::parse`], so a cycle or a missing
/// dependency does not fail an unrelated `vjs main.ts` discovery.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskMap {
    tasks: BTreeMap<TaskName, TaskDefinition>,
}

impl TaskMap {
    /// Returns whether the map contains no tasks.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Returns the number of tasks.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// Returns the definition named `name`, if it is present.
    ///
    /// A name that is not a key returns `None`. The lookup does not require
    /// `name` to pass the task-name grammar.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&TaskDefinition> {
        self.tasks.get(name)
    }

    /// Returns tasks in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&TaskName, &TaskDefinition)> {
        self.tasks.iter()
    }

    /// Orders `name` after its dependencies.
    ///
    /// The walk is depth-first. Dependencies run in listed order, and a name
    /// that is reachable by more than one path is emitted once, at its first
    /// visit. A name already on the stack is a cycle. A missing root or a
    /// dependency that is not in the map is [`Error::TaskMissingDependency`].
    ///
    /// This method does not stat the filesystem and does not look at `cwd`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskMissingDependency`] when `name` or one of its
    /// dependencies is absent, or [`Error::TaskCycle`] when the walk reaches a
    /// name already on the stack. An error is not a runnable empty schedule.
    pub fn schedule(&self, name: &str) -> Result<Vec<TaskName>, Error> {
        if !self.tasks.contains_key(name) {
            return Err(Error::TaskMissingDependency {
                task: name.to_owned(),
                missing: name.to_owned(),
            });
        }
        let mut stack = Vec::new();
        let mut emitted = BTreeSet::new();
        let mut order = Vec::new();
        self.visit(name, &mut stack, &mut emitted, &mut order)?;
        Ok(order)
    }

    fn visit(
        &self,
        name: &str,
        stack: &mut Vec<TaskName>,
        emitted: &mut BTreeSet<TaskName>,
        order: &mut Vec<TaskName>,
    ) -> Result<(), Error> {
        if emitted.contains(name) {
            return Ok(());
        }
        if let Some(start) = stack.iter().position(|item| item.as_str() == name) {
            let mut cycle: Vec<String> = stack[start..]
                .iter()
                .map(|item| item.as_str().to_owned())
                .collect();
            cycle.push(name.to_owned());
            return Err(Error::TaskCycle { cycle });
        }
        let Some((current, definition)) = self.tasks.get_key_value(name) else {
            return Err(Error::TaskMissingDependency {
                task: name.to_owned(),
                missing: name.to_owned(),
            });
        };
        let current = current.clone();
        let dependencies = definition.dependencies.clone();
        stack.push(current.clone());
        for dependency in &dependencies {
            if !self.tasks.contains_key(dependency.as_str()) {
                return Err(Error::TaskMissingDependency {
                    task: name.to_owned(),
                    missing: dependency.as_str().to_owned(),
                });
            }
            self.visit(dependency.as_str(), stack, emitted, order)?;
        }
        stack.pop();
        emitted.insert(current.clone());
        order.push(current);
        Ok(())
    }
}

pub(crate) fn parse_tasks(value: &Value) -> Result<TaskMap, Error> {
    let Some(object) = value.as_object() else {
        return Err(invalid(format!(
            "`tasks` must be an object, not {}",
            kind_name(value)
        )));
    };
    if object.len() > MAX_TASKS {
        return Err(invalid(format!("there are more than {MAX_TASKS} tasks")));
    }
    let mut tasks = BTreeMap::new();
    for (key, value) in object {
        let name = TaskName::parse(key)?;
        let definition = parse_task_definition(value)?;
        tasks.insert(name, definition);
    }
    Ok(TaskMap { tasks })
}

fn parse_task_definition(value: &Value) -> Result<TaskDefinition, Error> {
    match value {
        Value::String(command) => Ok(TaskDefinition {
            command: parse_command(command)?,
            description: None,
            dependencies: Vec::new(),
            cwd: None,
        }),
        Value::Object(object) => {
            let mut command = None;
            let mut description = None;
            let mut dependencies = Vec::new();
            let mut cwd = None;
            for (key, value) in object {
                match key.as_str() {
                    "command" => command = Some(parse_command(string(value, "a task command")?)?),
                    "description" => {
                        description = Some(parse_task_description(string(
                            value,
                            "a task description",
                        )?)?);
                    }
                    "dependencies" => dependencies = parse_dependencies(value)?,
                    "cwd" => cwd = Some(parse_cwd(string(value, "a task cwd")?)?),
                    _ => return Err(invalid("a task object contains an unknown field")),
                }
            }
            let command = command.ok_or_else(|| invalid("a task command is required"))?;
            Ok(TaskDefinition {
                command,
                description,
                dependencies,
                cwd,
            })
        }
        other => Err(invalid(format!(
            "a task must be a string or an object, not {}",
            kind_name(other)
        ))),
    }
}

fn parse_command(raw: &str) -> Result<String, Error> {
    if raw.len() > MAX_TASK_COMMAND_BYTES {
        return Err(invalid(format!(
            "a task command is over the {MAX_TASK_COMMAND_BYTES}-byte limit"
        )));
    }
    if raw.trim().is_empty() {
        return Err(invalid("a task command must not be empty"));
    }
    if has_disallowed_control(raw) {
        return Err(invalid("a task command contains a control character"));
    }
    Ok(raw.to_owned())
}

fn parse_task_description(raw: &str) -> Result<String, Error> {
    if raw.len() > MAX_TASK_DESCRIPTION_BYTES {
        return Err(invalid(format!(
            "a task description is over the {MAX_TASK_DESCRIPTION_BYTES}-byte limit"
        )));
    }
    if has_disallowed_control(raw) {
        return Err(invalid("a task description contains a control character"));
    }
    Ok(raw.to_owned())
}

fn parse_dependencies(value: &Value) -> Result<Vec<TaskName>, Error> {
    let Some(items) = value.as_array() else {
        return Err(invalid(format!(
            "task dependencies must be an array, not {}",
            kind_name(value)
        )));
    };
    if items.len() > MAX_TASK_DEPENDENCIES {
        return Err(invalid(format!(
            "a task has more than {MAX_TASK_DEPENDENCIES} dependencies"
        )));
    }
    let mut names = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let raw = string(item, "a task dependency")?;
        let name =
            TaskName::parse(raw).map_err(|_| invalid("a task dependency name is invalid"))?;
        if !seen.insert(name.as_str().to_owned()) {
            return Err(invalid("a task dependency is duplicated"));
        }
        names.push(name);
    }
    Ok(names)
}

fn parse_cwd(raw: &str) -> Result<String, Error> {
    if raw.is_empty() || raw.len() > MAX_TASK_CWD_BYTES {
        return Err(invalid(format!(
            "a task cwd must be 1 to {MAX_TASK_CWD_BYTES} bytes"
        )));
    }
    if raw.trim() != raw {
        return Err(invalid("a task cwd must not start or end with whitespace"));
    }
    if raw.chars().any(char::is_control) {
        return Err(invalid("a task cwd contains a control character"));
    }
    if raw.contains('\\')
        || raw.contains('!')
        || raw.contains('*')
        || raw.contains('?')
        || raw.contains('[')
        || raw.contains(']')
        || raw.contains('{')
        || raw.contains('}')
    {
        return Err(invalid("a task cwd contains a forbidden character"));
    }
    if raw.starts_with('/') || is_windows_drive_path(raw) {
        return Err(invalid("a task cwd must be a relative path"));
    }
    if raw
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(invalid(
            "a task cwd contains an empty, `.`, or `..` segment",
        ));
    }
    Ok(raw.to_owned())
}

fn validate_task_name(raw: &str) -> Result<(), Error> {
    if raw.is_empty() || raw.len() > MAX_TASK_NAME_BYTES {
        return Err(invalid(format!(
            "a task name must be 1 to {MAX_TASK_NAME_BYTES} bytes"
        )));
    }
    let first = raw.as_bytes()[0];
    if !(first.is_ascii_alphanumeric() || first == b'_') {
        return Err(invalid(
            "a task name must start with an ASCII letter, digit, or underscore",
        ));
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'-'))
    {
        return Err(invalid(
            "a task name may contain only ASCII letters, digits, `_`, `:`, and `-`",
        ));
    }
    Ok(())
}

fn has_disallowed_control(raw: &str) -> bool {
    raw.chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
}

fn string<'a>(value: &'a Value, what: &str) -> Result<&'a str, Error> {
    value
        .as_str()
        .ok_or_else(|| invalid(format!("{what} must be a string, not {}", kind_name(value))))
}

fn kind_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidField {
        field: "tasks",
        reason: reason.into(),
    }
}
