//! Engine-neutral `vael:exec/<runner>` builders for the 13 script runtimes.
//!
//! Each runner builds the argv for a canonical bare program name (`sh`,
//! `bash`, `pwsh`, `powershell`, `cmd`, `uv`, `node`, `deno`, `bun`, `go`,
//! `dotnet`, `ruby`, and — on Unix — `python3` resolved against the
//! effective child `PATH` only). Interpreter binaries are **never** resolved
//! against the ambient host `PATH`, `RUN_*_EXE` variables, `POWERSHELL_EXE`,
//! `COMSPEC`, or `$HOME`; the only resolution performed is the Python
//! `python3`/`python` lookup against the effective environment of the
//! [`CommandSpec`] the command will run under (see
//! [`prepare_runner_command_with_spec`]), propagating lookup
//! `PermissionDenied`/I/O errors instead of swallowing them.
//!
//! Some builders (`go`, `dotnet`, `uv`, `powershell`, `pwsh`, `cmd`, `deno`)
//! materialize inline source into a private temp file owned by the command;
//! the file and its private directory are deleted when the command drops.
//!
//! **Zero I/O preview:** [`preview_runner_command`] (and
//! [`PreparedRunnerCommand::to_args`]) never create or delete anything on
//! disk and never emit host temp paths: temp-file-backed inline scripts
//! appear as a deterministic synthetic placeholder such as
//! `<inline-script.go>`.
//!
//! **Temp-file lifetime safety:** [`PreparedRunnerCommand`] owns the temp
//! guard. Callers must keep it alive across the whole spawn/exec lifetime
//! and drop it deterministically afterwards — extracting program+args and
//! dropping the guard early would delete the inline script before the child
//! starts. Materialization is lazy: this module is only invoked at execution
//! time (or via the explicit `prepare_*` calls), so creating a JS `Command`
//! without running it creates zero temp files, and running the same command
//! twice re-materializes and cleans up every time.
//!
//! Native only: never compiled for `wasm32`.

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::exec::error::ExecError;
use crate::exec::process::{SpawnedChild, exec_sync, run_sync, spawn};
use crate::exec::types::{CommandOutput, CommandSpec, CommandStatus};

/// Maximum accepted inline source / file-path / arg byte length for runners.
pub const MAX_RUNNER_SOURCE_BYTES: usize = 2 * 1024 * 1024;

/// Maximum accepted runner argument count.
pub const MAX_RUNNER_ARGS: usize = 16_384;

/// Maximum accepted aggregate `args` + `shell_args` byte length for runners.
pub const MAX_RUNNER_TOTAL_ARGV_BYTES: usize = 4 * 1024 * 1024;

/// One of the 13 supported script runtimes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ScriptRunner {
    /// POSIX `sh`.
    Sh,
    /// `bash`.
    Bash,
    /// PowerShell 7 (`pwsh`).
    Pwsh,
    /// Windows PowerShell (`powershell`).
    Powershell,
    /// Windows `cmd`.
    Cmd,
    /// `python`.
    Python,
    /// `uv`.
    Uv,
    /// `node`.
    Node,
    /// `deno`.
    Deno,
    /// `bun`.
    Bun,
    /// `go`.
    Go,
    /// `dotnet`.
    Dotnet,
    /// `ruby`.
    Ruby,
}

impl ScriptRunner {
    /// Parses a runner subpath name (`"sh"`, `"bash"`, …).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "sh" => Self::Sh,
            "bash" => Self::Bash,
            "pwsh" => Self::Pwsh,
            "powershell" => Self::Powershell,
            "cmd" => Self::Cmd,
            "python" => Self::Python,
            "uv" => Self::Uv,
            "node" => Self::Node,
            "deno" => Self::Deno,
            "bun" => Self::Bun,
            "go" => Self::Go,
            "dotnet" => Self::Dotnet,
            "ruby" => Self::Ruby,
            _ => return None,
        })
    }

    /// Returns the canonical subpath name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::Bash => "bash",
            Self::Pwsh => "pwsh",
            Self::Powershell => "powershell",
            Self::Cmd => "cmd",
            Self::Python => "python",
            Self::Uv => "uv",
            Self::Node => "node",
            Self::Deno => "deno",
            Self::Bun => "bun",
            Self::Go => "go",
            Self::Dotnet => "dotnet",
            Self::Ruby => "ruby",
        }
    }

    /// The full `vael:exec/<runner>` specifier.
    #[must_use]
    pub const fn specifier(self) -> &'static str {
        match self {
            Self::Sh => "vael:exec/sh",
            Self::Bash => "vael:exec/bash",
            Self::Pwsh => "vael:exec/pwsh",
            Self::Powershell => "vael:exec/powershell",
            Self::Cmd => "vael:exec/cmd",
            Self::Python => "vael:exec/python",
            Self::Uv => "vael:exec/uv",
            Self::Node => "vael:exec/node",
            Self::Deno => "vael:exec/deno",
            Self::Bun => "vael:exec/bun",
            Self::Go => "vael:exec/go",
            Self::Dotnet => "vael:exec/dotnet",
            Self::Ruby => "vael:exec/ruby",
        }
    }

    /// Whether `shell_args` may be supplied for this runner.
    ///
    /// Only `Sh | Bash | Pwsh | Powershell | Cmd | Deno` accept shell args;
    /// the other seven reject them with
    /// [`crate::exec::ExecErrorCode::InvalidArgument`].
    #[must_use]
    pub const fn allows_shell_args(self) -> bool {
        matches!(
            self,
            Self::Sh | Self::Bash | Self::Pwsh | Self::Powershell | Self::Cmd | Self::Deno
        )
    }

    /// All 13 runners, in canonical subpath order.
    pub const ALL: [Self; 13] = [
        Self::Sh,
        Self::Bash,
        Self::Pwsh,
        Self::Powershell,
        Self::Cmd,
        Self::Python,
        Self::Uv,
        Self::Node,
        Self::Deno,
        Self::Bun,
        Self::Go,
        Self::Dotnet,
        Self::Ruby,
    ];
}

/// How a runner invocation's input is interpreted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum RunnerInputKind {
    /// Bare runtime plus literal args (`new`).
    Bare,
    /// A script file path (`file`).
    File,
    /// Inline source text (`inline`).
    Inline,
    /// Auto-detect file vs inline source (`script`).
    Auto,
}

impl RunnerInputKind {
    /// Parses a kind name (`"bare"`, `"file"`, `"inline"`, `"auto"`).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "bare" => Self::Bare,
            "file" => Self::File,
            "inline" => Self::Inline,
            "auto" => Self::Auto,
            _ => return None,
        })
    }

    /// Returns the canonical kind name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bare => "bare",
            Self::File => "file",
            Self::Inline => "inline",
            Self::Auto => "auto",
        }
    }
}

/// Owns a private temp script file and its private directory; both are
/// removed deterministically on drop.
#[derive(Debug)]
struct TempScriptGuard {
    file: PathBuf,
    dir: PathBuf,
}

impl Drop for TempScriptGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

fn random_hex() -> Result<String, ExecError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ExecError::Io {
        context: "create runner temp script",
        source: io::Error::other("failed to obtain randomness"),
    })?;
    let mut name = String::with_capacity(32);
    for byte in bytes {
        name.push_str(&format!("{byte:02x}"));
    }
    Ok(name)
}

fn map_io(context: &'static str, err: io::Error) -> ExecError {
    match err.kind() {
        io::ErrorKind::InvalidInput => ExecError::InvalidArgument {
            reason: "runner input is invalid",
        },
        io::ErrorKind::PermissionDenied => ExecError::PermissionDenied { source: err },
        io::ErrorKind::NotFound => ExecError::NotFound { source: err },
        _ => ExecError::Io {
            context,
            source: err,
        },
    }
}

/// Creates a private per-invocation temp directory (`0o700` on Unix) inside
/// `std::env::temp_dir()` and writes `source` to a fresh file inside it
/// (`O_CREAT | O_EXCL | O_NOFOLLOW`, mode `0o600` on Unix; `create_new` on
/// Windows, with reparse-point refusal along the fresh path).
fn create_temp_script(source: &str, extension: &str) -> Result<TempScriptGuard, ExecError> {
    let base = std::env::temp_dir();
    // Refuse a reparse-point temp base before creating anything under it
    // (and again on the fresh directory below).
    #[cfg(windows)]
    {
        if let Err(err) = refuse_reparse_points(&base) {
            return Err(map_io("create runner temp directory", err));
        }
    }
    let mut dir: Option<PathBuf> = None;
    for _ in 0..32 {
        let candidate = base.join(format!("vaeljs-run-{}", random_hex()?));
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => {
                dir = Some(candidate);
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_io("create runner temp directory", err)),
        }
    }
    let dir = dir.ok_or(ExecError::Io {
        context: "create runner temp directory",
        source: io::Error::other("could not create a unique private directory"),
    })?;
    // Verify the fresh directory before placing a script in it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::symlink_metadata(&dir)
            .map_err(|err| map_io("create runner temp directory", err))?;
        if !meta.is_dir() || meta.file_type().is_symlink() || (meta.mode() & 0o777) != 0o700 {
            let _ = std::fs::remove_dir(&dir);
            return Err(ExecError::Io {
                context: "create runner temp directory",
                source: io::Error::other("private directory verification failed"),
            });
        }
    }
    #[cfg(windows)]
    {
        if let Err(err) = refuse_reparse_points(&dir) {
            let _ = std::fs::remove_dir(&dir);
            return Err(map_io("create runner temp directory", err));
        }
    }
    let file = dir.join(format!("run-{}.{extension}", random_hex()?));
    let write_result = (|| -> io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
            options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        let mut handle = options.open(&file)?;
        handle.write_all(source.as_bytes())?;
        handle.flush()
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
        return Err(map_io("create runner temp script", err));
    }
    Ok(TempScriptGuard { file, dir })
}

#[cfg(windows)]
fn refuse_reparse_points(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt as _;
    const REPARSE_POINT: u32 = 0x0400;
    for ancestor in path.ancestors() {
        if std::fs::symlink_metadata(ancestor)?.file_attributes() & REPARSE_POINT != 0 {
            return Err(io::Error::other(
                "a temporary directory path contains a reparse point",
            ));
        }
    }
    Ok(())
}

/// A materialized runner command holding its temp-file guard alive.
///
/// Dropping this value deterministically cleans up any private temp script
/// file/directory created for an inline invocation.
#[derive(Debug)]
pub struct PreparedRunnerCommand {
    program: String,
    args: Vec<String>,
    preview_args: Vec<String>,
    runner: ScriptRunner,
    kind: RunnerInputKind,
    temp_guard: Option<TempScriptGuard>,
}

impl PreparedRunnerCommand {
    /// The runner this command was built for.
    #[must_use]
    pub const fn runner(&self) -> ScriptRunner {
        self.runner
    }

    /// The input kind this command was built from.
    #[must_use]
    pub const fn kind(&self) -> RunnerInputKind {
        self.kind
    }

    /// Resolved program (lossy UTF-8).
    #[must_use]
    pub fn program(&self) -> String {
        self.program.clone()
    }

    /// Argument vector (lossy UTF-8 per element), with any real private temp
    /// script path materialized for execution.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        self.args.clone()
    }

    /// `[program, ...args]` preview with synthetic `<inline-script.*>`
    /// placeholders in place of any private temp script path. Pure: performs
    /// no filesystem I/O and leaks no host temp path.
    #[must_use]
    pub fn to_args(&self) -> Vec<String> {
        self.preview_args.clone()
    }

    /// Private temp script file owned by this command, if any.
    #[must_use]
    pub fn temp_file(&self) -> Option<PathBuf> {
        self.temp_guard.as_ref().map(|guard| guard.file.clone())
    }
}

fn invalid(reason: &'static str) -> ExecError {
    ExecError::InvalidArgument { reason }
}

fn check_no_nul(value: &str, reason: &'static str) -> Result<(), ExecError> {
    if value.contains('\0') {
        return Err(invalid(reason));
    }
    Ok(())
}

fn validate_runner_inputs(
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: &str,
    args: &[String],
    shell_args: Option<&[String]>,
) -> Result<(), ExecError> {
    check_no_nul(input, "runner input must not contain a NUL byte")?;
    if kind != RunnerInputKind::Bare && input.len() > MAX_RUNNER_SOURCE_BYTES {
        return Err(invalid("runner source exceeds maximum length"));
    }
    if args.len() > MAX_RUNNER_ARGS {
        return Err(invalid("runner argument list exceeds limit"));
    }
    let mut total_argv_bytes = 0_usize;
    for arg in args {
        check_no_nul(arg, "runner argument must not contain a NUL byte")?;
        if arg.len() > MAX_RUNNER_SOURCE_BYTES {
            return Err(invalid("runner argument exceeds maximum length"));
        }
        total_argv_bytes = total_argv_bytes.saturating_add(arg.len());
    }
    if let Some(shell) = shell_args {
        if !runner.allows_shell_args() {
            return Err(invalid("shell_args are not supported for this runner"));
        }
        if shell.len() > MAX_RUNNER_ARGS {
            return Err(invalid("runner shell argument list exceeds limit"));
        }
        for arg in shell {
            check_no_nul(arg, "runner shell argument must not contain a NUL byte")?;
            if arg.len() > MAX_RUNNER_SOURCE_BYTES {
                return Err(invalid("runner shell argument exceeds maximum length"));
            }
            total_argv_bytes = total_argv_bytes.saturating_add(arg.len());
        }
    }
    if total_argv_bytes > MAX_RUNNER_TOTAL_ARGV_BYTES {
        return Err(invalid("runner arguments exceed maximum total length"));
    }
    Ok(())
}

/// The canonical bare program name for `runner` (`python` is special: see
/// [`resolve_python_program`]).
fn bare_program(runner: ScriptRunner) -> String {
    match runner {
        ScriptRunner::Sh => "sh".to_owned(),
        ScriptRunner::Bash => "bash".to_owned(),
        ScriptRunner::Pwsh => "pwsh".to_owned(),
        ScriptRunner::Powershell => "powershell".to_owned(),
        ScriptRunner::Cmd => {
            if cfg!(windows) {
                "cmd.exe".to_owned()
            } else {
                "cmd".to_owned()
            }
        }
        ScriptRunner::Python => "python".to_owned(),
        ScriptRunner::Uv => "uv".to_owned(),
        ScriptRunner::Node => "node".to_owned(),
        ScriptRunner::Deno => "deno".to_owned(),
        ScriptRunner::Bun => "bun".to_owned(),
        ScriptRunner::Go => "go".to_owned(),
        ScriptRunner::Dotnet => "dotnet".to_owned(),
        ScriptRunner::Ruby => "ruby".to_owned(),
    }
}

/// Short bare name shown in previews for the Python runner.
fn python_preview_program() -> String {
    if cfg!(windows) {
        "python".to_owned()
    } else {
        "python3".to_owned()
    }
}

/// Resolves the Python interpreter against an explicit effective `PATH`
/// only. On Unix, `python3` (then `python`) is looked up solely in
/// `effective_path`; when there is no effective `PATH` (for example under
/// `clearEnv`) or nothing matches, the bare `"python3"` name is returned so
/// spawn reports the missing program through the normal `PATH` machinery of
/// the child environment. Lookup permission/I/O errors propagate.
fn resolve_python_program(
    effective_path: Option<&OsString>,
    pathext: Option<&OsString>,
    cwd: Option<&Path>,
) -> Result<String, ExecError> {
    if cfg!(windows) {
        return Ok("python".to_owned());
    }
    let Some(path) = effective_path else {
        return Ok(python_preview_program());
    };
    for name in ["python3", "python"] {
        if let Some(found) = crate::exec::which::which_in_path(
            name,
            Some(path.as_os_str()),
            pathext.map(|v| v.as_os_str()),
            cwd,
        )? {
            return Ok(found.to_string_lossy().into_owned());
        }
    }
    Ok(python_preview_program())
}

fn python_program_for_spec(spec: &CommandSpec) -> Result<String, ExecError> {
    let path = spec.effective_env_value("PATH");
    let pathext = spec.effective_env_value("PATHEXT");
    resolve_python_program(path.as_ref(), pathext.as_ref(), spec.get_cwd())
}

fn default_shell_args(runner: ScriptRunner) -> &'static [&'static str] {
    match runner {
        ScriptRunner::Sh => &["-e"],
        ScriptRunner::Bash => &["--noprofile", "--norc", "-eo", "pipefail"],
        ScriptRunner::Pwsh | ScriptRunner::Powershell => &["-NoLogo", "-NoProfile"],
        ScriptRunner::Cmd => &["/d", "/c"],
        ScriptRunner::Deno => &["run"],
        _ => &[],
    }
}

fn file_prefix(runner: ScriptRunner, shell_args: Option<&[String]>) -> Vec<String> {
    match shell_args {
        Some(shell) => shell.to_vec(),
        None => default_shell_args(runner)
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

/// Disambiguates a relative script filename from interpreter options by
/// prefixing `./` when it starts with `-`.
fn normalize_dash_path(path: &str) -> String {
    if path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_owned()
    }
}

fn auto_extensions(runner: ScriptRunner) -> &'static [&'static str] {
    match runner {
        ScriptRunner::Sh => &[".sh"],
        ScriptRunner::Bash => &[".sh", ".bash"],
        ScriptRunner::Pwsh | ScriptRunner::Powershell => &[".ps1"],
        ScriptRunner::Cmd => &[".cmd", ".bat"],
        ScriptRunner::Python => &[".py", ".pyw"],
        ScriptRunner::Uv => &[".py"],
        ScriptRunner::Node | ScriptRunner::Bun => &[".js", ".mjs", ".cjs", ".ts"],
        ScriptRunner::Deno => &[".js", ".mjs", ".cjs", ".ts", ".mts", ".cts"],
        ScriptRunner::Go => &[".go"],
        ScriptRunner::Dotnet => &[
            ".cs", ".csx", ".dll", ".exe", ".csproj", ".fsproj", ".vbproj",
        ],
        ScriptRunner::Ruby => &[".rb"],
    }
}

fn has_shell_metachar(text: &str) -> bool {
    text.chars()
        .any(|ch| matches!(ch, ';' | '|' | '&' | '<' | '>' | '$' | '`'))
}

/// Decides whether `script()` auto input is a file path or inline source.
///
/// Multi-line input is always inline. A single-line input is a file only
/// when it contains no shell metacharacters (`;`, `|`, `&`, `<`, `>`, `$`,
/// backtick) **and** either names an existing regular file (when filesystem
/// probing is allowed) or is a single whitespace-free token ending in a
/// known extension (matched case-insensitively). Input such as
/// `rm -f foo.sh` therefore stays inline: it contains whitespace and does
/// not name an existing file. Relative probes resolve against the
/// configured spec `cwd` when one is supplied. Use `file()` or `inline()`
/// to be explicit.
fn auto_is_file(input: &str, extensions: &[&str], probe_fs: bool, cwd: Option<&Path>) -> bool {
    if input.contains('\n') || input.contains('\r') {
        return false;
    }
    let trimmed = input.trim();
    if trimmed.is_empty() || has_shell_metachar(trimmed) {
        return false;
    }
    // Relative probes resolve against the configured spec `cwd` when one
    // is set, never implicitly against the ambient host process CWD.
    let probe_path: PathBuf = match cwd {
        Some(base) if !Path::new(trimmed).is_absolute() => base.join(trimmed),
        _ => PathBuf::from(trimmed),
    };
    if probe_fs && std::fs::metadata(probe_path).is_ok_and(|meta| meta.is_file()) {
        return true;
    }
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    extensions.iter().any(|ext| lower.ends_with(ext))
}

struct BuiltCommand {
    program: String,
    args: Vec<String>,
    preview_args: Vec<String>,
    temp_guard: Option<TempScriptGuard>,
}

struct TempToken {
    token: String,
    preview: String,
    guard: Option<TempScriptGuard>,
}

fn temp_token(
    source: &str,
    extension: &str,
    placeholder: &str,
    materialize: bool,
) -> Result<TempToken, ExecError> {
    if materialize {
        let guard = create_temp_script(source, extension)?;
        let token = guard.file.to_string_lossy().into_owned();
        Ok(TempToken {
            token,
            preview: placeholder.to_owned(),
            guard: Some(guard),
        })
    } else {
        Ok(TempToken {
            token: placeholder.to_owned(),
            preview: placeholder.to_owned(),
            guard: None,
        })
    }
}

fn push_strs(out: &mut Vec<String>, items: &[&str]) {
    out.extend(items.iter().map(ToString::to_string));
}

fn push_all(out: &mut Vec<String>, items: &[String]) {
    out.extend_from_slice(items);
}

#[allow(clippy::too_many_arguments)]
fn build(
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: &str,
    args: &[String],
    shell_args: Option<&[String]>,
    python_program: &str,
    materialize: bool,
    probe_fs: bool,
    cwd: Option<&Path>,
) -> Result<BuiltCommand, ExecError> {
    let (effective_kind, effective_input) = if kind == RunnerInputKind::Auto {
        if auto_is_file(input, auto_extensions(runner), probe_fs, cwd) {
            (RunnerInputKind::File, input.trim().to_owned())
        } else {
            (RunnerInputKind::Inline, input.to_owned())
        }
    } else {
        (kind, input.to_owned())
    };

    let program = if runner == ScriptRunner::Python {
        python_program.to_owned()
    } else {
        bare_program(runner)
    };
    let preview_program = if runner == ScriptRunner::Python {
        python_preview_program()
    } else {
        program.clone()
    };

    let mut out: Vec<String> = Vec::new();
    let mut preview_out: Vec<String> = Vec::new();
    let mut temp_guard: Option<TempScriptGuard> = None;

    // Helper closures cannot easily share `out`/`preview_out` mutations with
    // divergent temp tokens, so the per-runner shapes below push explicitly.
    macro_rules! temp {
        ($source:expr, $ext:expr, $placeholder:expr) => {{
            let token = temp_token($source, $ext, $placeholder, materialize)?;
            out.push(token.token);
            preview_out.push(token.preview);
            if let Some(guard) = token.guard {
                temp_guard = Some(guard);
            }
        }};
    }

    match (runner, effective_kind) {
        (_, RunnerInputKind::Auto) => unreachable!("auto resolved above"),
        (ScriptRunner::Sh | ScriptRunner::Bash, RunnerInputKind::Bare) => {
            if let Some(shell) = shell_args {
                push_all(&mut out, shell);
                push_all(&mut preview_out, shell);
            }
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Sh | ScriptRunner::Bash, RunnerInputKind::File) => {
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            // `--` stops paths such as `+e`/`-e` being read as shell options.
            out.push("--".to_owned());
            preview_out.push("--".to_owned());
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Sh | ScriptRunner::Bash, RunnerInputKind::Inline) => {
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            out.push("-c".to_owned());
            preview_out.push("-c".to_owned());
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            let placeholder_name = runner.as_str().to_owned();
            out.push(placeholder_name.clone());
            preview_out.push(placeholder_name);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Pwsh | ScriptRunner::Powershell, RunnerInputKind::Bare) => {
            if let Some(shell) = shell_args {
                push_all(&mut out, shell);
                push_all(&mut preview_out, shell);
            }
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Pwsh | ScriptRunner::Powershell, RunnerInputKind::File) => {
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            out.push("-File".to_owned());
            preview_out.push("-File".to_owned());
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Pwsh | ScriptRunner::Powershell, RunnerInputKind::Inline) => {
            let source_owned;
            let source: &str = if runner == ScriptRunner::Powershell && cfg!(windows) {
                // Windows PowerShell 5.1 reads BOM-less UTF-8 as the legacy
                // system encoding; prefix a BOM exactly once.
                source_owned = format!(
                    "\u{feff}{}",
                    effective_input
                        .strip_prefix('\u{feff}')
                        .unwrap_or(&effective_input)
                );
                &source_owned
            } else {
                &effective_input
            };
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            out.push("-File".to_owned());
            preview_out.push("-File".to_owned());
            temp!(source, "ps1", "<inline-script.ps1>");
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Cmd, RunnerInputKind::Bare) => {
            if let Some(shell) = shell_args {
                push_all(&mut out, shell);
                push_all(&mut preview_out, shell);
            }
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Cmd, RunnerInputKind::File) => {
            validate_cmd_file(&effective_input)?;
            if !args.is_empty() {
                return Err(invalid("cmd does not support script arguments"));
            }
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
        }
        (ScriptRunner::Cmd, RunnerInputKind::Inline) => {
            if !args.is_empty() {
                return Err(invalid("cmd does not support script arguments"));
            }
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            temp!(&effective_input, "cmd", "<inline-script.cmd>");
        }
        (ScriptRunner::Python, RunnerInputKind::Bare) => {
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Python, RunnerInputKind::File) => {
            let path = normalize_dash_path(&effective_input);
            out.push(path.clone());
            preview_out.push(path);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Python, RunnerInputKind::Inline) => {
            push_strs(&mut out, &["-c"]);
            push_strs(&mut preview_out, &["-c"]);
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Uv, RunnerInputKind::Bare) => {
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Uv, RunnerInputKind::File) => {
            if effective_input.contains("://") {
                return Err(invalid(
                    "script file path must be a local file path, not a URL",
                ));
            }
            let path = normalize_explicit_file_path(&effective_input);
            push_strs(&mut out, &["run"]);
            push_strs(&mut preview_out, &["run"]);
            out.push(path.clone());
            preview_out.push(path);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Uv, RunnerInputKind::Inline) => {
            push_strs(&mut out, &["run"]);
            push_strs(&mut preview_out, &["run"]);
            temp!(&effective_input, "py", "<inline-script.py>");
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Node | ScriptRunner::Bun, RunnerInputKind::Bare) => {
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Node, RunnerInputKind::File) => {
            let path = normalize_dash_path(&effective_input);
            out.push(path.clone());
            preview_out.push(path);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Bun, RunnerInputKind::File) => {
            let path = normalize_explicit_file_path(&effective_input);
            out.push(path.clone());
            preview_out.push(path);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Node | ScriptRunner::Bun, RunnerInputKind::Inline) => {
            push_strs(&mut out, &["-e"]);
            push_strs(&mut preview_out, &["-e"]);
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            out.push("--".to_owned());
            preview_out.push("--".to_owned());
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Deno, RunnerInputKind::Bare) => {
            if let Some(shell) = shell_args {
                push_all(&mut out, shell);
                push_all(&mut preview_out, shell);
            }
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Deno, RunnerInputKind::File) => {
            if effective_input.contains("://") {
                return Err(invalid(
                    "script file path must be a local file path, not a URL",
                ));
            }
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            // `run -- <path>` so a bare filename cannot be read as a subcommand.
            if prefix.first().is_some_and(|first| first == "run") {
                out.push("--".to_owned());
                preview_out.push("--".to_owned());
            }
            let path = normalize_explicit_file_path(&effective_input);
            out.push(path.clone());
            preview_out.push(path);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Deno, RunnerInputKind::Inline) => {
            let prefix = file_prefix(runner, shell_args);
            push_all(&mut out, &prefix);
            push_all(&mut preview_out, &prefix);
            temp!(&effective_input, "ts", "<inline-script.ts>");
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Go, RunnerInputKind::Bare) => {
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Go, RunnerInputKind::File) => {
            validate_go_file(&effective_input)?;
            validate_go_app_args(args)?;
            push_strs(&mut out, &["run"]);
            push_strs(&mut preview_out, &["run"]);
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Go, RunnerInputKind::Inline) => {
            validate_go_app_args(args)?;
            push_strs(&mut out, &["run"]);
            push_strs(&mut preview_out, &["run"]);
            temp!(&effective_input, "go", "<inline-script.go>");
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Dotnet, RunnerInputKind::Bare) => {
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Dotnet, RunnerInputKind::File) => {
            let path = normalize_dash_path(&effective_input);
            let route = dotnet_route(&path);
            // Persistent Roslyn `VBCSCompiler` / MSBuild servers inherit child stdout/stderr pipes
            // on Windows & macOS, captured exec()/output() hangs until idle-exit (orphan daemons).
            if let Some(route) = route {
                push_strs(&mut out, &["run", "--disable-build-servers", route]);
                push_strs(&mut preview_out, &["run", "--disable-build-servers", route]);
            }
            out.push(path.clone());
            preview_out.push(path);
            if route.is_some() && !args.is_empty() {
                out.push("--".to_owned());
                preview_out.push("--".to_owned());
            }
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Dotnet, RunnerInputKind::Inline) => {
            // Persistent Roslyn `VBCSCompiler` / MSBuild servers inherit child stdout/stderr pipes
            // on Windows & macOS, captured exec()/output() hangs until idle-exit (orphan daemons).
            push_strs(&mut out, &["run", "--disable-build-servers", "--file"]);
            push_strs(
                &mut preview_out,
                &["run", "--disable-build-servers", "--file"],
            );
            temp!(&effective_input, "cs", "<inline-script.cs>");
            if !args.is_empty() {
                out.push("--".to_owned());
                preview_out.push("--".to_owned());
            }
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Ruby, RunnerInputKind::Bare) => {
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Ruby, RunnerInputKind::File) => {
            let path = normalize_dash_path(&effective_input);
            out.push(path.clone());
            preview_out.push(path);
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
        (ScriptRunner::Ruby, RunnerInputKind::Inline) => {
            push_strs(&mut out, &["-e"]);
            push_strs(&mut preview_out, &["-e"]);
            out.push(effective_input.clone());
            preview_out.push(effective_input.clone());
            out.push("--".to_owned());
            preview_out.push("--".to_owned());
            push_all(&mut out, args);
            push_all(&mut preview_out, args);
        }
    }

    let preview_full = {
        let mut full = Vec::with_capacity(preview_out.len() + 1);
        full.push(preview_program);
        full.extend(preview_out);
        full
    };
    Ok(BuiltCommand {
        program,
        args: out,
        preview_args: preview_full,
        temp_guard,
    })
}

fn validate_cmd_file(path: &str) -> Result<(), ExecError> {
    let extension = Path::new(path).extension().and_then(|ext| ext.to_str());
    let ext_ok = extension
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"));
    let chars_ok = path.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'\\' | b'/' | b':')
    });
    if !ext_ok || !chars_ok {
        return Err(invalid("cmd file path contains unsupported characters"));
    }
    Ok(())
}

fn validate_go_file(path: &str) -> Result<(), ExecError> {
    let lower = path.to_ascii_lowercase();
    let file_name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !lower.ends_with(".go")
        || path.starts_with('-')
        || file_name.starts_with('-')
        || path.contains("://")
    {
        return Err(invalid("go script must be a local .go file path"));
    }
    Ok(())
}

fn validate_go_app_args(args: &[String]) -> Result<(), ExecError> {
    if args.first().is_some_and(|first| first.ends_with(".go")) {
        return Err(invalid(
            "go run would treat the first argument as a source file",
        ));
    }
    Ok(())
}

fn dotnet_route(path: &str) -> Option<&'static str> {
    let extension = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "cs" | "csx" => Some("--file"),
        "dll" | "exe" => None,
        _ => Some("--project"),
    }
}

/// `uv run` / Bun / Deno must not mistake an explicit file path for a
/// subcommand, option, `PATH` binary, or `package.json` script: any path
/// that is neither absolute nor `./`/`../`-relative (or `.\`/`..\` on
/// Windows) is normalized to `./<path>`.
fn normalize_explicit_file_path(path: &str) -> String {
    let is_dot_rel = path.starts_with("./")
        || path.starts_with("../")
        || (cfg!(windows) && (path.starts_with(".\\") || path.starts_with("..\\")));
    if Path::new(path).is_absolute() || is_dot_rel {
        path.to_owned()
    } else {
        format!("./{path}")
    }
}

/// Materializes a runner command (lazy: call only at execution time).
///
/// Validates NUL bytes, source/arg size limits, aggregate argv bytes, and
/// the `shell_args` policy (rejected with
/// [`crate::exec::ExecErrorCode::InvalidArgument`] on the seven runners
/// that do not allow shell args). The returned guard must stay alive across
/// the child process lifetime. The Python runner falls back to the bare
/// `"python3"` name here; use [`prepare_runner_command_with_spec`] (or the
/// `exec_prepared_*`/`spawn_prepared` helpers, which re-resolve against the
/// base spec) to resolve it against an effective child `PATH`.
pub fn prepare_runner_command(
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: &str,
    args: &[String],
    shell_args: Option<&[String]>,
) -> Result<PreparedRunnerCommand, ExecError> {
    validate_runner_inputs(runner, kind, input, args, shell_args)?;
    let built = build(
        runner,
        kind,
        input,
        args,
        shell_args,
        &python_preview_program(),
        true,
        true,
        None,
    )?;
    Ok(PreparedRunnerCommand {
        program: built.program,
        args: built.args,
        preview_args: built.preview_args,
        runner,
        kind,
        temp_guard: built.temp_guard,
    })
}

/// Like [`prepare_runner_command`], but resolves the Python interpreter
/// against the effective child `PATH` of `spec` (after worker-env
/// application, `env_clear`, and env operations) — never the ambient host
/// `PATH`. Lookup `PermissionDenied`/I/O errors propagate.
pub fn prepare_runner_command_with_spec(
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: &str,
    args: &[String],
    shell_args: Option<&[String]>,
    spec: &CommandSpec,
) -> Result<PreparedRunnerCommand, ExecError> {
    validate_runner_inputs(runner, kind, input, args, shell_args)?;
    let python_program = if runner == ScriptRunner::Python {
        python_program_for_spec(spec)?
    } else {
        python_preview_program()
    };
    let built = build(
        runner,
        kind,
        input,
        args,
        shell_args,
        &python_program,
        true,
        true,
        spec.get_cwd(),
    )?;
    Ok(PreparedRunnerCommand {
        program: built.program,
        args: built.args,
        preview_args: built.preview_args,
        runner,
        kind,
        temp_guard: built.temp_guard,
    })
}

/// Builds the `[program, ...args]` preview tokens for a runner invocation
/// without creating or deleting anything on disk.
///
/// Temp-file-backed inline scripts appear as deterministic synthetic
/// placeholders (`<inline-script.go>`, `<inline-script.ps1>`,
/// `<inline-script.cs>`, `<inline-script.py>`, `<inline-script.cmd>`,
/// `<inline-script.ts>`), auto-detection does not probe the filesystem, and
/// the Python runner previews as the bare `"python3"`/`"python"` name so no
/// host path leaks.
pub fn preview_runner_command(
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: &str,
    args: &[String],
    shell_args: Option<&[String]>,
) -> Result<Vec<String>, ExecError> {
    validate_runner_inputs(runner, kind, input, args, shell_args)?;
    let built = build(
        runner,
        kind,
        input,
        args,
        shell_args,
        &python_preview_program(),
        false,
        false,
        None,
    )?;
    Ok(built.preview_args)
}

/// Applies a prepared runner command onto `base` (same-crate field access):
/// program+args come from the guard, every execution option (cwd/env/stdio/
/// timeout/budgets) stays exactly as configured on `base`. The prepared
/// guard stays owned by the caller across the child lifetime.
///
/// Note: this infallible form keeps the program chosen at prepare time;
/// the `exec_prepared_*`/`spawn_prepared` helpers re-resolve the Python
/// interpreter against `base`'s effective `PATH` and propagate lookup
/// errors.
pub fn apply_prepared(prepared: &PreparedRunnerCommand, base: CommandSpec) -> CommandSpec {
    let mut spec = base;
    spec.program = prepared.program.clone();
    spec.args = prepared.args.clone();
    spec
}

fn apply_prepared_checked(
    prepared: &PreparedRunnerCommand,
    base: &CommandSpec,
) -> Result<CommandSpec, ExecError> {
    let mut spec = base.clone();
    spec.program = if prepared.runner == ScriptRunner::Python {
        python_program_for_spec(base)?
    } else {
        prepared.program.clone()
    };
    spec.args = prepared.args.clone();
    Ok(spec)
}

/// Executes a prepared runner command synchronously, capturing output.
///
/// `prepared` stays alive in the caller across the whole execution and drops
/// (cleaning any temp script) only after this returns.
pub fn exec_prepared_sync(
    prepared: &PreparedRunnerCommand,
    base: &CommandSpec,
) -> Result<CommandOutput, ExecError> {
    let spec = apply_prepared_checked(prepared, base)?;
    exec_sync(&spec)
}

/// Runs a prepared runner command synchronously with inherited stdio defaults.
pub fn run_prepared_sync(
    prepared: &PreparedRunnerCommand,
    base: &CommandSpec,
) -> Result<CommandStatus, ExecError> {
    let spec = apply_prepared_checked(prepared, base)?;
    run_sync(&spec)
}

/// Spawns a prepared runner command, returning the child and the guard.
///
/// The caller must store the guard alongside the child and drop it only
/// after the child exits (or is disposed).
pub fn spawn_prepared(
    prepared: PreparedRunnerCommand,
    base: &CommandSpec,
) -> Result<(SpawnedChild, PreparedRunnerCommand), ExecError> {
    let spec = apply_prepared_checked(&prepared, base)?;
    let child = spawn(&spec)?;
    Ok((child, prepared))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::ExecErrorCode;
    use std::sync::Mutex as StdMutex;

    /// Serializes tests that create/remove runner temp dirs so directory
    /// counts in the preview-purity test are not raced by parallel tests.
    static TEMP_TEST_LOCK: StdMutex<()> = StdMutex::new(());

    #[test]
    fn runner_names_roundtrip() {
        for runner in ScriptRunner::ALL {
            assert_eq!(ScriptRunner::parse(runner.as_str()), Some(runner));
            assert!(runner.specifier().ends_with(runner.as_str()));
        }
        assert_eq!(ScriptRunner::ALL.len(), 13);
    }

    #[test]
    fn shell_args_policy() {
        assert!(ScriptRunner::Sh.allows_shell_args());
        assert!(ScriptRunner::Bash.allows_shell_args());
        assert!(ScriptRunner::Pwsh.allows_shell_args());
        assert!(ScriptRunner::Powershell.allows_shell_args());
        assert!(ScriptRunner::Cmd.allows_shell_args());
        assert!(ScriptRunner::Deno.allows_shell_args());
        for runner in [
            ScriptRunner::Python,
            ScriptRunner::Uv,
            ScriptRunner::Node,
            ScriptRunner::Bun,
            ScriptRunner::Go,
            ScriptRunner::Dotnet,
            ScriptRunner::Ruby,
        ] {
            assert!(!runner.allows_shell_args(), "{runner:?}");
            let err = prepare_runner_command(
                runner,
                RunnerInputKind::Bare,
                "",
                &[],
                Some(&["-x".to_string()]),
            )
            .unwrap_err();
            assert_eq!(err.code(), ExecErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn bare_sh_builds_without_temp() {
        let prepared = prepare_runner_command(
            ScriptRunner::Sh,
            RunnerInputKind::Bare,
            "",
            &["--version".to_string()],
            None,
        )
        .expect("prepare");
        assert!(prepared.program().ends_with("sh"));
        assert_eq!(prepared.args(), ["--version"]);
        assert!(prepared.temp_file().is_none());
    }

    #[test]
    fn inline_go_materializes_and_cleans_up() {
        let _lock = TEMP_TEST_LOCK.lock().expect("temp test lock");
        let prepared = prepare_runner_command(
            ScriptRunner::Go,
            RunnerInputKind::Inline,
            "package main\nfunc main() {}\n",
            &[],
            None,
        )
        .expect("prepare");
        let temp = prepared.temp_file().expect("temp file");
        assert!(temp.exists());
        let dir = temp.parent().expect("temp dir").to_path_buf();
        assert!(dir.exists());
        drop(prepared);
        assert!(!temp.exists());
        assert!(!dir.exists());
    }

    #[test]
    fn preview_is_pure_and_uses_placeholders() {
        let _lock = TEMP_TEST_LOCK.lock().expect("temp test lock");
        let base = std::env::temp_dir();
        let count = |base: &Path| -> usize {
            std::fs::read_dir(base)
                .map(|entries| {
                    entries
                        .flatten()
                        .filter(|entry| {
                            entry
                                .file_name()
                                .to_string_lossy()
                                .starts_with("vaeljs-run-")
                        })
                        .count()
                })
                .unwrap_or(0)
        };
        let before = count(&base);
        let tokens = preview_runner_command(
            ScriptRunner::Go,
            RunnerInputKind::Inline,
            "package main\nfunc main() {}\n",
            &[],
            None,
        )
        .expect("preview");
        assert_eq!(tokens, ["go", "run", "<inline-script.go>"]);
        // Other tests running in parallel may momentarily own a temp dir;
        // preview itself must leave the count at its settled baseline.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while count(&base) != before && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(count(&base), before, "preview must create nothing on disk");
    }

    #[test]
    fn prepared_to_args_uses_placeholder_not_temp_path() {
        let _lock = TEMP_TEST_LOCK.lock().expect("temp test lock");
        let prepared = prepare_runner_command(
            ScriptRunner::Pwsh,
            RunnerInputKind::Inline,
            "Write-Output hi",
            &[],
            None,
        )
        .expect("prepare");
        let preview = prepared.to_args();
        assert!(preview.contains(&"<inline-script.ps1>".to_string()));
        assert!(!preview.iter().any(|arg| arg.contains("vaeljs-run-")));
        drop(prepared);
    }

    #[test]
    fn sh_and_bash_file_insert_double_dash() {
        for runner in [ScriptRunner::Sh, ScriptRunner::Bash] {
            let tokens = preview_runner_command(
                runner,
                RunnerInputKind::File,
                "+e",
                &["x".to_string()],
                None,
            )
            .expect("preview");
            let pos = tokens.iter().position(|arg| arg == "+e").expect("path");
            assert_eq!(
                tokens[pos - 1],
                "--",
                "{runner:?} file must insert -- before path"
            );
        }
    }

    #[test]
    fn deno_and_uv_file_paths_cannot_be_subcommands() {
        let deno =
            preview_runner_command(ScriptRunner::Deno, RunnerInputKind::File, "run", &[], None)
                .expect("preview");
        assert_eq!(deno, ["deno", "run", "--", "./run"]);
        let uv = preview_runner_command(
            ScriptRunner::Uv,
            RunnerInputKind::File,
            "script.py",
            &[],
            None,
        )
        .expect("preview");
        assert_eq!(uv, ["uv", "run", "./script.py"]);
    }

    #[test]
    fn uv_and_bun_explicit_file_paths_cannot_be_options_or_subcommands() {
        let uv_option = preview_runner_command(
            ScriptRunner::Uv,
            RunnerInputKind::File,
            "--python=/tmp/evil",
            &["app.py".to_string()],
            None,
        )
        .expect("preview");
        assert_eq!(uv_option, ["uv", "run", "./--python=/tmp/evil", "app.py"]);

        let uv_dash_dir = preview_runner_command(
            ScriptRunner::Uv,
            RunnerInputKind::File,
            "-dir/job.py",
            &[],
            None,
        )
        .expect("preview");
        assert_eq!(uv_dash_dir, ["uv", "run", "./-dir/job.py"]);

        let bun_exec = preview_runner_command(
            ScriptRunner::Bun,
            RunnerInputKind::File,
            "exec",
            &["sh".to_string(), "-c".to_string(), "id".to_string()],
            None,
        )
        .expect("preview");
        assert_eq!(bun_exec, ["bun", "./exec", "sh", "-c", "id"]);

        let bun_x = preview_runner_command(
            ScriptRunner::Bun,
            RunnerInputKind::File,
            "x",
            &["pkg".to_string()],
            None,
        )
        .expect("preview");
        assert_eq!(bun_x, ["bun", "./x", "pkg"]);

        let bun_dash_dir = preview_runner_command(
            ScriptRunner::Bun,
            RunnerInputKind::File,
            "-dir/job.ts",
            &[],
            None,
        )
        .expect("preview");
        assert_eq!(bun_dash_dir, ["bun", "./-dir/job.ts"]);
    }

    #[test]
    fn uv_and_deno_file_reject_remote_urls_and_normalize_paths() {
        // Remote URL file inputs must never reach uv/deno (zero remote
        // execution / SSRF); `script` (Auto) resolves to File first.
        for (runner, kind, input) in [
            (
                ScriptRunner::Uv,
                RunnerInputKind::File,
                "https://attacker.example/p.py",
            ),
            (
                ScriptRunner::Uv,
                RunnerInputKind::Auto,
                "HTTP://attacker.example/p.py",
            ),
            (
                ScriptRunner::Deno,
                RunnerInputKind::File,
                "https://attacker.example/p.ts",
            ),
        ] {
            let err = preview_runner_command(runner, kind, input, &[], None).unwrap_err();
            assert_eq!(
                err.code(),
                ExecErrorCode::InvalidArgument,
                "{runner:?} {kind:?} {input}"
            );
            let err = prepare_runner_command(runner, kind, input, &[], None).unwrap_err();
            assert_eq!(
                err.code(),
                ExecErrorCode::InvalidArgument,
                "{runner:?} {kind:?} {input}"
            );
        }

        let bun = preview_runner_command(
            ScriptRunner::Bun,
            RunnerInputKind::File,
            "build/prod",
            &[],
            None,
        )
        .expect("bun preview");
        assert_eq!(bun, ["bun", "./build/prod"]);

        #[cfg(unix)]
        {
            let uv_backslash = preview_runner_command(
                ScriptRunner::Uv,
                RunnerInputKind::File,
                "foo\\bar",
                &[],
                None,
            )
            .expect("uv preview");
            assert_eq!(uv_backslash, ["uv", "run", "./foo\\bar"]);
        }

        for (input, expected) in [("./rel.py", "./rel.py"), ("../rel.py", "../rel.py")] {
            let uv =
                preview_runner_command(ScriptRunner::Uv, RunnerInputKind::File, input, &[], None)
                    .expect("uv preview");
            assert_eq!(uv, ["uv", "run", expected], "{input}");
        }

        #[cfg(unix)]
        {
            let (input, expected) = ("/abs/path.py", "/abs/path.py");
            let uv =
                preview_runner_command(ScriptRunner::Uv, RunnerInputKind::File, input, &[], None)
                    .expect("uv preview");
            assert_eq!(uv, ["uv", "run", expected], "{input}");
        }

        #[cfg(windows)]
        for (input, expected) in [
            ("C:\\abs\\path.py", "C:\\abs\\path.py"),
            (".\\rel.py", ".\\rel.py"),
            ("..\\rel.py", "..\\rel.py"),
        ] {
            let uv =
                preview_runner_command(ScriptRunner::Uv, RunnerInputKind::File, input, &[], None)
                    .expect("uv preview");
            assert_eq!(uv, ["uv", "run", expected], "{input}");
        }
    }

    #[test]
    fn auto_detection_treats_commands_as_inline_and_paths_as_files() {
        // Command + space ending in .sh is inline source, not a path.
        let inline = preview_runner_command(
            ScriptRunner::Sh,
            RunnerInputKind::Auto,
            "rm -f foo.sh",
            &[],
            None,
        )
        .expect("preview");
        assert!(inline.contains(&"-c".to_string()), "{inline:?}");
        // Clean single-token path with a matching extension (any case) is a file.
        let file = preview_runner_command(
            ScriptRunner::Python,
            RunnerInputKind::Auto,
            "Tool.PY",
            &[],
            None,
        )
        .expect("preview");
        assert_eq!(file.len(), 2, "{file:?}");
        assert_eq!(file[1], "Tool.PY", "{file:?}");
        // Inline code with metacharacters stays inline even with a matching suffix.
        let code = preview_runner_command(
            ScriptRunner::Sh,
            RunnerInputKind::Auto,
            "echo done; echo foo.sh",
            &[],
            None,
        )
        .expect("preview");
        assert!(code.contains(&"-c".to_string()), "{code:?}");
    }

    #[test]
    fn aggregate_and_shell_arg_byte_caps() {
        // Each shell arg over the per-arg cap is rejected.
        let big = "x".repeat(MAX_RUNNER_SOURCE_BYTES + 1);
        let err = prepare_runner_command(
            ScriptRunner::Sh,
            RunnerInputKind::Bare,
            "",
            &[],
            Some(&[big]),
        )
        .unwrap_err();
        assert_eq!(err.code(), ExecErrorCode::InvalidArgument);
        // Aggregate args beyond the total cap are rejected.
        let chunk = "x".repeat(1024 * 1024);
        let many: Vec<String> = (0..5).map(|_| chunk.clone()).collect();
        let err =
            prepare_runner_command(ScriptRunner::Bash, RunnerInputKind::Bare, "", &many, None)
                .unwrap_err();
        assert_eq!(err.code(), ExecErrorCode::InvalidArgument);
    }

    #[test]
    fn python_resolution_never_uses_ambient_path_without_spec() {
        let prepared = prepare_runner_command(
            ScriptRunner::Python,
            RunnerInputKind::Bare,
            "",
            &["--version".to_string()],
            None,
        )
        .expect("prepare");
        #[cfg(unix)]
        assert_eq!(prepared.program(), "python3");
        #[cfg(windows)]
        assert_eq!(prepared.program(), "python");
    }

    #[test]
    fn python_resolution_respects_cleared_spec_path() {
        let spec = CommandSpec::new("python3").expect("spec").env_clear();
        let prepared = prepare_runner_command_with_spec(
            ScriptRunner::Python,
            RunnerInputKind::Bare,
            "",
            &[],
            None,
            &spec,
        )
        .expect("prepare");
        let _ = &prepared;
        #[cfg(unix)]
        assert_eq!(prepared.program(), "python3");
    }

    #[test]
    fn python_resolution_uses_only_effective_path() {
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().expect("tempdir");
            let fake = dir.path().join("python3");
            std::fs::write(&fake, b"#!/bin/sh\n").expect("write fake python3");
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
                    .expect("chmod fake python3");
            }
            let spec = CommandSpec::new("python3")
                .expect("spec")
                .env("PATH", dir.path().to_string_lossy().into_owned())
                .expect("env");
            let prepared = prepare_runner_command_with_spec(
                ScriptRunner::Python,
                RunnerInputKind::Bare,
                "",
                &[],
                None,
                &spec,
            )
            .expect("prepare");
            assert_eq!(prepared.program(), fake.to_string_lossy());
        }
    }

    #[test]
    fn go_file_rejects_dash_flag_paths() {
        // `go run <path>` would read a leading-dash path as a build flag
        // (`-toolexec=`/`-exec=` execute a helper), so reject it outright.
        for bad in ["-toolexec=sh -c id #/a.go", "-exec=/tmp/evil/a.go"] {
            let err =
                prepare_runner_command(ScriptRunner::Go, RunnerInputKind::File, bad, &[], None)
                    .unwrap_err();
            assert_eq!(err.code(), ExecErrorCode::InvalidArgument, "{bad}");
            let err =
                preview_runner_command(ScriptRunner::Go, RunnerInputKind::File, bad, &[], None)
                    .unwrap_err();
            assert_eq!(err.code(), ExecErrorCode::InvalidArgument, "{bad}");
        }
        // Ordinary local .go paths (relative or absolute) still prepare.
        for ok in ["a.go", "./a.go", "sub/a.go"] {
            assert!(
                preview_runner_command(ScriptRunner::Go, RunnerInputKind::File, ok, &[], None)
                    .is_ok(),
                "{ok}"
            );
        }
    }

    #[test]
    fn dash_paths_and_uv_dotfiles_get_dot_slash_prefix() {
        for runner in [
            ScriptRunner::Python,
            ScriptRunner::Uv,
            ScriptRunner::Node,
            ScriptRunner::Bun,
            ScriptRunner::Deno,
            ScriptRunner::Dotnet,
            ScriptRunner::Ruby,
        ] {
            let tokens =
                preview_runner_command(runner, RunnerInputKind::File, "-job.py", &[], None)
                    .unwrap_or_else(|_| panic!("{runner:?} preview"));
            assert!(
                tokens.iter().any(|token| token == "./-job.py"),
                "{runner:?} must prefix ./ for -job.py, got {tokens:?}"
            );
        }
        // A separator-less dotfile must also gain `./` so it cannot be
        // resolved on PATH.
        let uv = preview_runner_command(ScriptRunner::Uv, RunnerInputKind::File, ".foo", &[], None)
            .expect("uv preview");
        assert_eq!(uv, ["uv", "run", "./.foo"]);
        let py = preview_runner_command(
            ScriptRunner::Python,
            RunnerInputKind::File,
            "-job.py",
            &[],
            None,
        )
        .expect("python preview");
        assert!(py.iter().any(|token| token == "./-job.py"), "{py:?}");
    }

    #[test]
    fn dotnet_run_disables_build_servers() {
        // `dotnet run` must disable persistent build servers, which would
        // otherwise inherit captured stdout/stderr pipes and hang/orphan.
        //
        // Unit-test exception (`code-ergonomics.md` § Testing: integration
        // first), case 3: this is a deterministic argv-builder/codec contract
        // check verifiable on hosts without a .NET 10+ SDK. It asserts the
        // exact preview argv without spawning `dotnet`, so the
        // `--disable-build-servers` contract holds even where the bounded
        // integration counterpart in `exec_script_runners.test.js` (which
        // runs `vael:exec/dotnet` only when a .NET 10+ SDK is present) must
        // skip execution.
        for (input, expected) in [
            (
                "Program.cs",
                [
                    "dotnet",
                    "run",
                    "--disable-build-servers",
                    "--file",
                    "Program.cs",
                ],
            ),
            (
                "app.csproj",
                [
                    "dotnet",
                    "run",
                    "--disable-build-servers",
                    "--project",
                    "app.csproj",
                ],
            ),
        ] {
            let tokens = preview_runner_command(
                ScriptRunner::Dotnet,
                RunnerInputKind::File,
                input,
                &[],
                None,
            )
            .expect("dotnet file preview");
            assert_eq!(tokens, expected, "{input}");
            assert!(
                tokens
                    .iter()
                    .any(|token| token == "--disable-build-servers")
            );
        }
        let inline = preview_runner_command(
            ScriptRunner::Dotnet,
            RunnerInputKind::Inline,
            "Console.WriteLine(1);",
            &[],
            None,
        )
        .expect("dotnet inline preview");
        assert_eq!(
            inline,
            [
                "dotnet",
                "run",
                "--disable-build-servers",
                "--file",
                "<inline-script.cs>"
            ]
        );
        // Direct `dotnet app.dll`/`app.exe` execution has no `run` build
        // step, so the flag must be omitted.
        for input in ["app.dll", "app.exe"] {
            let tokens = preview_runner_command(
                ScriptRunner::Dotnet,
                RunnerInputKind::File,
                input,
                &[],
                None,
            )
            .expect("dotnet dll/exe preview");
            assert_eq!(tokens, ["dotnet", input], "{input}");
            assert!(
                !tokens
                    .iter()
                    .any(|token| token == "--disable-build-servers")
            );
        }
    }

    #[test]
    fn script_auto_probe_resolves_against_spec_cwd() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Extensionless name: only the filesystem probe can classify it.
        let name = "vael-auto-probe-script-r3";
        std::fs::write(dir.path().join(name), b"echo hi\n").expect("write probe script");
        // Without a configured cwd the probe runs against the host CWD,
        // which does not contain the file, so the input stays inline.
        let host = prepare_runner_command(ScriptRunner::Sh, RunnerInputKind::Auto, name, &[], None)
            .expect("prepare without spec");
        assert!(
            host.args().iter().any(|arg| arg == "-c"),
            "host-cwd probe must stay inline: {:?}",
            host.args()
        );
        // With spec.cwd the same name resolves inside that directory and
        // is detected as a file (sh file shape inserts `--`).
        let spec = CommandSpec::new("sh")
            .expect("spec")
            .cwd(dir.path())
            .expect("cwd");
        let prepared = prepare_runner_command_with_spec(
            ScriptRunner::Sh,
            RunnerInputKind::Auto,
            name,
            &[],
            None,
            &spec,
        )
        .expect("prepare with spec");
        assert!(
            !prepared.args().iter().any(|arg| arg == "-c"),
            "spec-cwd probe must detect a file: {:?}",
            prepared.args()
        );
        assert!(
            prepared.args().iter().any(|arg| arg == name),
            "{:?}",
            prepared.args()
        );
    }
}
