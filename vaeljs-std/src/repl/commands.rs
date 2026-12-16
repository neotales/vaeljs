//! Dot-command parsing, bounded source loading, and `.save` transcripts.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vaeljs_module_policy::repl::SyntaxMode;

/// Stable diagnostic code for shell dot-command usage errors.
pub(crate) const REPL_COMMAND: &str = "REPL_COMMAND";
/// Stable diagnostic code for `.editor` on a non-full-TTY mode.
pub(crate) const REPL_TTY_REQUIRED: &str = "REPL_TTY_REQUIRED";
/// Stable diagnostic code for `.load` failures.
pub(crate) const REPL_LOAD: &str = "REPL_LOAD";
/// Stable diagnostic code for `.save` failures.
pub(crate) const REPL_SAVE: &str = "REPL_SAVE";

/// Maximum source bytes accepted from `.load`.
pub(crate) const MAX_LOAD_BYTES: usize = 256 * 1024;
/// Maximum saved transcript bytes including separators and final LF.
pub(crate) const MAX_TRANSCRIPT_BYTES: usize = 256 * 1024;
/// Maximum UTF-8 bytes accepted for one command path argument.
pub(crate) const MAX_COMMAND_PATH_BYTES: usize = 4096;

/// One recognizable dot-command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DotCommand {
    Help,
    Exit,
    Clear,
    Break,
    Editor,
    Load(PathBuf),
    Save(PathBuf),
    Modules,
}

/// Error from dot-command parsing or execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl CommandError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn render(&self) -> String {
        format!("{}: {}", self.code, self.message)
    }
}

/// Parses a whole physical line as a dot-command.
///
/// Returns `None` when the line is ordinary JavaScript/TypeScript, including
/// `.5`. A command candidate returns `Some(Ok(command))` or a command error.
pub(crate) fn parse_command_line(line: &str) -> Option<Result<DotCommand, CommandError>> {
    let trimmed = line.trim_matches([' ', '\t']);
    let rest = trimmed.strip_prefix('.')?;
    let name_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    if name_len == 0 {
        return None;
    }
    let name = &rest[..name_len];
    let tail = &rest[name_len..];
    if !tail.is_empty() && !tail.starts_with([' ', '\t']) {
        return None;
    }
    Some(parse_named_command(name, tail.trim_matches([' ', '\t'])))
}

fn parse_named_command(name: &str, argument: &str) -> Result<DotCommand, CommandError> {
    match name {
        "help" => no_argument(DotCommand::Help, name, argument),
        "exit" => no_argument(DotCommand::Exit, name, argument),
        "clear" => no_argument(DotCommand::Clear, name, argument),
        "break" => no_argument(DotCommand::Break, name, argument),
        "editor" => no_argument(DotCommand::Editor, name, argument),
        "modules" => no_argument(DotCommand::Modules, name, argument),
        "load" => Ok(DotCommand::Load(parse_path(name, argument)?)),
        "save" => Ok(DotCommand::Save(parse_path(name, argument)?)),
        _ => Err(CommandError::new(
            REPL_COMMAND,
            format!("unknown command `.{name}` (try .help)"),
        )),
    }
}

fn no_argument(
    command: DotCommand,
    name: &str,
    argument: &str,
) -> Result<DotCommand, CommandError> {
    if argument.is_empty() {
        Ok(command)
    } else {
        Err(CommandError::new(
            REPL_COMMAND,
            format!("`.{name}` does not accept arguments"),
        ))
    }
}

fn parse_path(name: &str, argument: &str) -> Result<PathBuf, CommandError> {
    if argument.is_empty() {
        return Err(CommandError::new(
            REPL_COMMAND,
            format!("`.{name}` requires a path"),
        ));
    }
    if argument.contains('\0') {
        return Err(CommandError::new(
            REPL_COMMAND,
            format!("`.{name}` path contains a NUL byte"),
        ));
    }
    let path_text = match argument.as_bytes().first().copied() {
        Some(quote @ (b'\'' | b'"')) => {
            if argument.len() < 2 || argument.as_bytes().last().copied() != Some(quote) {
                return Err(CommandError::new(
                    REPL_COMMAND,
                    format!("`.{name}` has an unmatched quote"),
                ));
            }
            &argument[1..argument.len() - 1]
        }
        Some(_) if argument.ends_with(['\'', '"']) => {
            return Err(CommandError::new(
                REPL_COMMAND,
                format!("`.{name}` has an unmatched quote"),
            ));
        }
        _ => argument,
    };
    if path_text.is_empty() {
        return Err(CommandError::new(
            REPL_COMMAND,
            format!("`.{name}` requires a path"),
        ));
    }
    if path_text.len() > MAX_COMMAND_PATH_BYTES {
        return Err(CommandError::new(
            REPL_COMMAND,
            format!("`.{name}` path exceeds 4096 bytes"),
        ));
    }
    Ok(PathBuf::from(path_text))
}

/// Parses a `.break` continuation line exactly.
pub(crate) fn is_standalone_break(line: &str) -> bool {
    line.trim_matches([' ', '\t']) == ".break"
}

/// Resolves a command path against the captured startup directory.
pub(crate) fn resolve_command_path(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// One loaded source file ready to become a single forced turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoadedSource {
    pub(crate) source: String,
    pub(crate) display_path: PathBuf,
    pub(crate) base_dir: PathBuf,
    pub(crate) syntax: SyntaxMode,
}

/// Result of loading a `.load` file.
pub(crate) enum LoadOutcome {
    Loaded(LoadedSource),
    Error(String),
}

/// Loads one bounded regular UTF-8 source file without following a final symlink.
pub(crate) fn load_source_file(cwd: &Path, raw_path: &Path) -> LoadOutcome {
    let path = resolve_command_path(cwd, raw_path);
    let display = path.display().to_string();
    let fail = |message: String| LoadOutcome::Error(message);
    let Some(syntax) = syntax_for_loaded_file(&path) else {
        return fail(format!(
            "{REPL_LOAD}: unsupported source file type: {display}"
        ));
    };
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = match options.open(&path) {
        Ok(file) => file,
        Err(error) => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                return fail(format!(
                    "{REPL_LOAD}: refusing to follow a symlink: {display}"
                ));
            }
            return fail(format!(
                "{REPL_LOAD}: cannot open {display}: {}",
                error.kind()
            ));
        }
    };
    let metadata = match file.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            return fail(format!(
                "{REPL_LOAD}: cannot inspect {display}: {}",
                error.kind()
            ));
        }
    };
    if !metadata.is_file() || is_reparse_or_symlink(&metadata) {
        return fail(format!("{REPL_LOAD}: refusing non-regular file: {display}"));
    }
    if metadata.len() > MAX_LOAD_BYTES as u64 {
        return fail(format!("{REPL_LOAD}: file exceeds 256 KiB: {display}"));
    }
    let mut bytes = Vec::new();
    if let Err(error) = (&mut file)
        .take((MAX_LOAD_BYTES as u64).saturating_add(1))
        .read_to_end(&mut bytes)
    {
        return fail(format!(
            "{REPL_LOAD}: cannot read {display}: {}",
            error.kind()
        ));
    }
    if bytes.len() > MAX_LOAD_BYTES {
        return fail(format!("{REPL_LOAD}: file exceeds 256 KiB: {display}"));
    }
    let mut source = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return fail(format!("{REPL_LOAD}: file is not valid UTF-8: {display}")),
    };
    let bom_len = source.len() - source.trim_start_matches('\u{feff}').len();
    if bom_len > 0 {
        source.drain(..bom_len);
    }
    if source.starts_with("#!") {
        match source.find('\n') {
            Some(index) => {
                source.replace_range(..index, "");
            }
            None => source.clear(),
        }
    }
    let base_dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cwd.to_path_buf());
    LoadOutcome::Loaded(LoadedSource {
        source,
        display_path: path,
        base_dir,
        syntax,
    })
}

fn syntax_for_loaded_file(path: &Path) -> Option<SyntaxMode> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".d.ts") {
        return None;
    }
    let extension = Path::new(name).extension().and_then(|ext| ext.to_str());
    match extension.map(str::to_ascii_lowercase).as_deref() {
        None => Some(SyntaxMode::TypeScript),
        Some("js" | "mjs" | "vjs") => Some(SyntaxMode::JavaScript),
        Some("ts" | "mts" | "vts") => Some(SyntaxMode::TypeScript),
        Some(_) => None,
    }
}

fn is_reparse_or_symlink(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

/// `.save` source transcript bounded independently of history.
#[derive(Clone, Debug, Default)]
pub(crate) struct Transcript {
    turns: Vec<String>,
    overflowed: bool,
}

impl Transcript {
    /// Creates an empty transcript.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Clears the transcript on `.clear` or hard reset.
    pub(crate) fn clear(&mut self) {
        self.turns.clear();
        self.overflowed = false;
    }

    /// Returns whether the transcript exceeded its bounded size.
    pub(crate) fn is_overflowed(&self) -> bool {
        self.overflowed
    }

    /// Records one successful original JS/TS turn.
    pub(crate) fn record(&mut self, source: &str) {
        if self.overflowed {
            return;
        }
        let extra = source.len() + if self.turns.is_empty() { 0 } else { 3 } + 1;
        let current: usize = self.turns.iter().map(String::len).sum::<usize>()
            + self.turns.len().saturating_sub(1) * 3
            + usize::from(!self.turns.is_empty());
        if current.saturating_add(extra) > MAX_TRANSCRIPT_BYTES {
            self.overflowed = true;
            return;
        }
        self.turns.push(source.to_owned());
    }

    /// Renders the transcript or `None` when empty.
    pub(crate) fn render(&self) -> Option<String> {
        if self.turns.is_empty() {
            return None;
        }
        let mut out = self.turns.join("\n;\n");
        out.push('\n');
        Some(out)
    }
}

static SAVE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Writes the transcript to a new file by staging a private sibling and
/// publishing it atomically without replacing an existing destination.
pub(crate) fn save_transcript(
    cwd: &Path,
    raw_path: &Path,
    transcript: &Transcript,
) -> Result<(), CommandError> {
    if transcript.is_overflowed() {
        return Err(CommandError::new(
            REPL_SAVE,
            "transcript exceeds 256 KiB and cannot be saved; use .clear",
        ));
    }
    let Some(text) = transcript.render() else {
        return Err(CommandError::new(
            REPL_SAVE,
            "no successful source turns to save",
        ));
    };
    if text.len() > MAX_TRANSCRIPT_BYTES {
        return Err(CommandError::new(
            REPL_SAVE,
            "transcript exceeds 256 KiB and cannot be saved",
        ));
    }
    let path = resolve_command_path(cwd, raw_path);
    let display = path.display().to_string();
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(CommandError::new(
            REPL_SAVE,
            format!("cannot create {display}: invalid file name"),
        ));
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let mut last_error = None;
    let mut temp_path = None;
    let mut temp_file = None;
    for _ in 0..32 {
        let counter = SAVE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.tmp-{pid}-{counter}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        match options.open(&candidate) {
            Ok(file) => {
                temp_path = Some(candidate);
                temp_file = Some(file);
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
            }
            Err(error) => {
                return Err(CommandError::new(
                    REPL_SAVE,
                    format!("cannot create {display}: {}", error.kind()),
                ));
            }
        }
    }
    let (Some(temp_path), Some(mut file)) = (temp_path, temp_file) else {
        let kind = last_error
            .map(|error| error.kind())
            .unwrap_or(io::ErrorKind::AlreadyExists);
        return Err(CommandError::new(
            REPL_SAVE,
            format!("cannot create {display}: {kind}"),
        ));
    };
    let write_result = (|| -> io::Result<()> {
        file.write_all(text.as_bytes())?;
        file.flush()?;
        file.sync_all()
    })();
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(CommandError::new(
            REPL_SAVE,
            format!("cannot write {display}: {}", error.kind()),
        ));
    }
    match fs::hard_link(&temp_path, &path) {
        Ok(()) => {
            let _ = fs::remove_file(&temp_path);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&temp_path);
            Err(CommandError::new(
                REPL_SAVE,
                format!("refusing to overwrite existing file: {display}"),
            ))
        }
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            Err(CommandError::new(
                REPL_SAVE,
                format!("cannot create {display}: {}", error.kind()),
            ))
        }
    }
}

/// `.help` usage text.
pub(crate) fn help_text() -> &'static str {
    "\
Commands:
  .help              show this help
  .exit              end the session
  .clear             reset bindings, modules and transcript (keeps history)
  .break             cancel the pending multiline input
  .editor            multiline editor (full TTY only); Enter adds LF, Ctrl+D submits, Ctrl+C discards
  .load <path>       evaluate one local source file as a single turn
  .save <path>       save successful source turns (source transcript, not state)
  .modules           list enabled built-in module specifiers

Keys: arrows/Home/End, Ctrl+A/E/B/F/K/U/W/L/Y, Ctrl+Left/Right, Up/Down history,
Ctrl+R reverse search, Tab completion, bracketed paste inserts without submitting.
Enter submits; Ctrl+C cancels input (discards the realm while running);
Ctrl+D deletes or exits on an empty prompt.
History is plaintext and may contain sensitive input; duplicate bindings are
rejected until .clear; a hard interrupt discards the realm and prints a fresh prompt.
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dot_commands_and_leave_js_alone() {
        assert_eq!(parse_command_line("  .help  "), Some(Ok(DotCommand::Help)));
        assert_eq!(parse_command_line(".5"), None);
        assert_eq!(parse_command_line("x.exit"), None);
        assert_eq!(
            parse_command_line(".load 'a b.vts'"),
            Some(Ok(DotCommand::Load(PathBuf::from("a b.vts"))))
        );
        assert!(parse_command_line(".load \"unterminated").is_some_and(|r| r.is_err()));
        assert!(parse_command_line(".help extra").is_some_and(|r| r.is_err()));
        assert!(parse_command_line(".nope").is_some_and(|r| r.is_err()));
    }

    #[test]
    fn save_transcript_stages_private_and_refuses_replacements() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut transcript = Transcript::new();
        transcript.record("1 + 2");
        save_transcript(dir.path(), Path::new("out.vts"), &transcript).expect("save transcript");
        let saved = fs::read_to_string(dir.path().join("out.vts")).expect("read saved");
        assert_eq!(saved, "1 + 2\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(dir.path().join("out.vts"))
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let before = fs::read(dir.path().join("out.vts")).expect("read before");
        let error = save_transcript(dir.path(), Path::new("out.vts"), &transcript)
            .expect_err("existing destination must not be replaced");
        assert_eq!(error.code, REPL_SAVE);
        assert_eq!(
            fs::read(dir.path().join("out.vts")).expect("read after"),
            before
        );
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn load_strips_all_leading_boms_linearly() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("bom.vts");
        let source = format!("{}1 + 2\n", "\u{feff}".repeat(16));
        fs::write(&path, source).expect("write source");
        match load_source_file(dir.path(), Path::new("bom.vts")) {
            LoadOutcome::Loaded(loaded) => assert_eq!(loaded.source, "1 + 2\n"),
            LoadOutcome::Error(message) => panic!("unexpected load error: {message}"),
        }
    }

    #[test]
    fn transcript_is_bounded_and_terminated() {
        let mut transcript = Transcript::new();
        transcript.record("1 + 2");
        transcript.record("3");
        assert_eq!(transcript.render().as_deref(), Some("1 + 2\n;\n3\n"));
        let mut huge = Transcript::new();
        huge.record(&"x".repeat(MAX_TRANSCRIPT_BYTES - 1));
        huge.record("y");
        assert!(huge.is_overflowed());
        assert!(huge.render().is_some());
    }
}
