//! Engine-neutral portable script execution for `vael:exec/script`.
//!
//! Wraps [`neotales_exec_script::Runner`] (the `.vrun` language: pipelines,
//! `&&`/`||`, `export`/`unset`, `if`/`else`, redirections, command
//! substitution) behind the hardened validation and bounds of `vael:exec`.
//! Native only: never compiled for `wasm32`.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::exec::error::ExecError;
use crate::exec::types::{DEFAULT_MAX_OUTPUT_BYTES, MAX_OUTPUT_BYTES, validate_env_key};

/// Maximum accepted script source size in bytes (`2 MiB`).
pub const MAX_SCRIPT_SOURCE_BYTES: usize = 2 * 1024 * 1024;

/// Maximum accepted script file size in bytes (`2 MiB`).
pub const MAX_SCRIPT_FILE_BYTES: usize = 2 * 1024 * 1024;

/// Hard ceiling for `timeout_ms` accepted by script execution (`10 min`).
pub const MAX_SCRIPT_TIMEOUT: Duration = Duration::from_secs(600);

/// Validated options for [`exec_script`], [`exec_script_file`], and friends.
///
/// All fields are validated by [`ScriptOptions::validate`] before any script
/// runs; invalid values fail with [`crate::exec::ExecErrorCode::InvalidArgument`].
#[derive(Clone, Debug, Default)]
pub struct ScriptOptions {
    /// Working directory for the script, if set.
    pub cwd: Option<PathBuf>,
    /// Environment variables set before the script starts.
    pub env: Vec<(String, String)>,
    /// Environment variable names removed before the script starts.
    pub env_remove: Vec<String>,
    /// Whether to clear the inherited environment (`env` still applies after).
    pub clear_env: bool,
    /// Positional arguments available to the script (`$1`, `$@`, ...).
    pub args: Vec<String>,
    /// Script-wide execution timeout, if set (bounded by [`MAX_SCRIPT_TIMEOUT`]).
    pub timeout: Option<Duration>,
    /// Maximum bytes retained per captured stream (default
    /// [`DEFAULT_MAX_OUTPUT_BYTES`], hard cap [`MAX_OUTPUT_BYTES`]).
    pub max_output_bytes: Option<usize>,
    /// Whether unredirected stdio is inherited instead of captured.
    pub inherit_stdio: bool,
    /// Complete inherited environment block (`WorkerEnvStore` snapshot in
    /// the engines). When `Some` and `clear_env` is false, the runner starts
    /// from exactly this block — the ambient host process environment is
    /// never read. When `None`, the runner inherits the host environment
    /// (direct-API default with no engine worker store).
    pub env_base: Option<BTreeMap<String, String>>,
    /// Cooperative cancellation flag checked before and after execution.
    /// `neotales_exec_script::Runner` exposes no external cancel handle, so
    /// a set flag cannot interrupt a run already in flight on this thread;
    /// engines race that thread against the `AbortSignal` and reject the JS
    /// promise promptly while the bounded runner finishes in the background.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl ScriptOptions {
    /// Validates every field against the `vael:exec` bounds.
    ///
    /// Rejects NUL bytes anywhere, empty/`=`-containing env keys, a missing or
    /// non-directory `cwd`, zero/overflowing timeouts, and output caps above
    /// [`MAX_OUTPUT_BYTES`] with [`crate::exec::ExecErrorCode::InvalidArgument`].
    pub fn validate(&self) -> Result<(), ExecError> {
        if let Some(cwd) = &self.cwd {
            crate::exec::types::validate_path_not_empty_or_nul(cwd, "working directory")?;
            let meta = std::fs::metadata(cwd).map_err(|err| match err.kind() {
                io::ErrorKind::NotFound => ExecError::NotFound { source: err },
                io::ErrorKind::PermissionDenied => ExecError::PermissionDenied { source: err },
                _ => ExecError::Io {
                    context: "stat script working directory",
                    source: err,
                },
            })?;
            if !meta.is_dir() {
                return Err(ExecError::InvalidArgument {
                    reason: "working directory is not a directory",
                });
            }
        }
        if self.env.len() > 4096 || self.env_remove.len() > 4096 || self.args.len() > 16_384 {
            return Err(ExecError::InvalidArgument {
                reason: "script options exceeds element limit",
            });
        }
        for (key, value) in &self.env {
            validate_env_key(key)?;
            if value.contains('\0') {
                return Err(ExecError::InvalidArgument {
                    reason: "environment variable value must not contain a NUL byte",
                });
            }
        }
        for key in &self.env_remove {
            validate_env_key(key)?;
        }
        if let Some(base) = &self.env_base {
            if base.len() > 4096 {
                return Err(ExecError::InvalidArgument {
                    reason: "script environment base exceeds element limit",
                });
            }
            for (key, value) in base {
                validate_env_key(key)?;
                if value.contains('\0') {
                    return Err(ExecError::InvalidArgument {
                        reason: "environment variable value must not contain a NUL byte",
                    });
                }
            }
        }
        let mut args_bytes = 0_usize;
        for arg in &self.args {
            if arg.contains('\0') {
                return Err(ExecError::InvalidArgument {
                    reason: "script argument must not contain a NUL byte",
                });
            }
            if arg.len() > MAX_SCRIPT_SOURCE_BYTES {
                return Err(ExecError::InvalidArgument {
                    reason: "script argument exceeds maximum length",
                });
            }
            args_bytes = args_bytes.saturating_add(arg.len());
        }
        if args_bytes > 4 * 1024 * 1024 {
            return Err(ExecError::InvalidArgument {
                reason: "script arguments exceed maximum total length",
            });
        }
        if let Some(timeout) = self.timeout {
            crate::exec::types::validate_positive_duration(timeout, "timeout")?;
            if timeout > MAX_SCRIPT_TIMEOUT {
                return Err(ExecError::InvalidArgument {
                    reason: "timeout exceeds maximum of 600 seconds",
                });
            }
        }
        if let Some(max) = self.max_output_bytes
            && (max == 0 || max > MAX_OUTPUT_BYTES)
        {
            return Err(ExecError::InvalidArgument {
                reason: "max_output_bytes out of range",
            });
        }
        Ok(())
    }

    fn effective_max_output(&self) -> usize {
        self.max_output_bytes.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)
    }

    fn build_runner(&self) -> neotales_exec_script::Runner {
        let mut runner = if self.clear_env {
            neotales_exec_script::Runner::new().env_clear()
        } else if let Some(base) = &self.env_base {
            // Worker-env isolation: seed from the explicit base block only,
            // never from the ambient host process environment.
            neotales_exec_script::Runner::new()
                .env_clear()
                .envs(base.iter().map(|(key, value)| (key.clone(), value.clone())))
        } else {
            neotales_exec_script::Runner::new()
        };
        if let Some(cwd) = &self.cwd {
            runner = runner.current_dir(cwd);
        }
        for (key, value) in &self.env {
            runner = runner.env(key, value);
        }
        for key in &self.env_remove {
            runner = runner.env_remove(key);
        }
        runner = runner.args(self.args.iter().cloned());
        if let Some(timeout) = self.timeout {
            runner = runner.timeout(timeout);
        }
        runner.max_output_bytes(self.effective_max_output())
    }
}

/// Captured result of a script execution (mirrors `neotales_exec_script::ScriptOutput`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptExecution {
    /// Exit code of the final statement.
    pub code: i32,
    /// Captured stdout bytes (empty when stdio was inherited).
    pub stdout: Vec<u8>,
    /// Captured stderr bytes (empty when stdio was inherited).
    pub stderr: Vec<u8>,
    /// Whether stdout bytes were discarded at the capture cap.
    pub stdout_truncated: bool,
    /// Whether stderr bytes were discarded at the capture cap.
    pub stderr_truncated: bool,
    /// Final script environment (without read-only runtime variables).
    pub env: BTreeMap<String, String>,
    /// Whether execution exceeded the configured timeout.
    pub timed_out: bool,
}

impl ScriptExecution {
    /// Whether the script finished with code `0` and did not time out.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.code == 0 && !self.timed_out
    }

    /// Decodes captured stdout lossily.
    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Splits captured stdout into lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.text().lines().map(str::to_owned).collect()
    }

    /// Decodes captured stderr lossily.
    #[must_use]
    pub fn error_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// Splits captured stderr into lines.
    #[must_use]
    pub fn error_lines(&self) -> Vec<String> {
        self.error_text().lines().map(str::to_owned).collect()
    }
}

fn invalid(reason: &'static str) -> ExecError {
    ExecError::InvalidArgument { reason }
}

/// Validates script source text without running it.
///
/// Enforces the NUL check and the [`MAX_SCRIPT_SOURCE_BYTES`] cap, then parses
/// via [`neotales_exec_script::Script::parse`]. Syntax errors map to
/// [`crate::exec::ExecErrorCode::InvalidArgument`].
pub fn parse_script(source: &str) -> Result<(), ExecError> {
    validate_source(source)?;
    neotales_exec_script::Script::parse(source)
        .map_err(|_| invalid("script source has a syntax error"))?;
    Ok(())
}

fn validate_source(source: &str) -> Result<(), ExecError> {
    if source.contains('\0') {
        return Err(invalid("script source must not contain a NUL byte"));
    }
    if source.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(invalid("script source exceeds maximum length"));
    }
    Ok(())
}

fn map_script_error(err: neotales_exec_script::Error, timeout: Option<Duration>) -> ExecError {
    use neotales_exec_script::Error;
    match err {
        Error::Parse { .. } => invalid("script source has a syntax error"),
        Error::Timeout => ExecError::Timeout {
            elapsed: timeout.unwrap_or(Duration::from_secs(300)),
        },
        Error::Arithmetic(_) => invalid("script arithmetic error"),
        Error::ReadOnlyVariable => invalid("script writes a read-only runtime variable"),
        // Each upstream limit variant maps to its own accurate message; none
        // of these is an output-size overflow.
        Error::LoopLimit => invalid("script loop iteration limit exceeded"),
        Error::IntermediateLimit => invalid("script intermediate byte limit exceeded"),
        Error::EnvironmentLimit => invalid("script live environment byte limit exceeded"),
        Error::WorkerLimit => invalid("script pipeline worker limit exceeded"),
        Error::Io { source, .. } => match source.kind() {
            io::ErrorKind::NotFound => ExecError::NotFound { source },
            io::ErrorKind::PermissionDenied => ExecError::PermissionDenied { source },
            _ => ExecError::Io {
                context: "run script",
                source,
            },
        },
        Error::Exec(inner) => map_exec_error(inner, timeout),
        _ => ExecError::Io {
            context: "run script",
            source: io::Error::other("script execution failed"),
        },
    }
}

fn map_exec_error(err: neotales_exec::Error, timeout: Option<Duration>) -> ExecError {
    use neotales_exec::Error as E;
    match err {
        E::NotFound { .. } => ExecError::NotFound {
            source: io::Error::from(io::ErrorKind::NotFound),
        },
        E::InvalidInput { .. } | E::EmptyCommand | E::Parse(_) => {
            invalid("script command has an invalid argument")
        }
        E::TimedOut { duration, .. } => ExecError::Timeout {
            elapsed: timeout.unwrap_or(duration),
        },
        E::Spawn { source, .. } | E::Wait { source, .. } => match source.kind() {
            io::ErrorKind::NotFound => ExecError::NotFound { source },
            io::ErrorKind::PermissionDenied => ExecError::PermissionDenied { source },
            _ => ExecError::Io {
                context: "run script command",
                source,
            },
        },
        E::OutputTooLarge { stream, limit, .. } => ExecError::OutputTooLarge {
            limit,
            stream: match stream {
                neotales_exec::OutputStream::Stdout => "stdout",
                neotales_exec::OutputStream::Stderr => "stderr",
            },
            stdout: Vec::new(),
            stderr: Vec::new(),
            stdout_hold: None,
            stderr_hold: None,
        },
        other => ExecError::Io {
            context: "run script command",
            source: io::Error::other(other.to_string()),
        },
    }
}

fn into_execution(out: neotales_exec_script::ScriptOutput, timed_out: bool) -> ScriptExecution {
    ScriptExecution {
        code: out.code,
        stdout: out.stdout,
        stderr: out.stderr,
        stdout_truncated: out.stdout_truncated,
        stderr_truncated: out.stderr_truncated,
        env: out.env,
        timed_out,
    }
}

/// Executes inline script `source` with validated `options` synchronously.
///
/// Captures output unless `options.inherit_stdio` is set. Cooperative
/// cancellation is provided by the runner's own timeout budget; engines layer
/// `AbortSignal` pre-checks on top for the async surface.
pub fn exec_script(source: &str, options: &ScriptOptions) -> Result<ScriptExecution, ExecError> {
    options.validate()?;
    if options
        .cancel
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return Err(ExecError::Aborted);
    }
    validate_source(source)?;
    let script = neotales_exec_script::Script::parse(source)
        .map_err(|_| invalid("script source has a syntax error"))?;
    let runner = options.build_runner();
    let result = if options.inherit_stdio {
        runner.run_parsed(&script)
    } else {
        runner.output_parsed(&script)
    };
    // The upstream runner has no external cancel handle: a cancellation
    // requested mid-run surfaces here as soon as the bounded runner returns,
    // while engines race the worker against the AbortSignal so the JS
    // promise still rejects promptly. Follow-up: teach
    // `neotales-exec-script` to accept an external cancellation flag.
    if options
        .cancel
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return Err(ExecError::Aborted);
    }
    match result {
        Ok(out) => Ok(into_execution(out, false)),
        Err(err) => Err(map_script_error(err, options.timeout)),
    }
}

/// Reads a script file for `execFile`: must be a regular file, not a symlink,
/// at most [`MAX_SCRIPT_FILE_BYTES`].
///
/// The file is opened once with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` on Unix
/// (or `FILE_FLAG_OPEN_REPARSE_POINT` on Windows) so a symlink/FIFO swap
/// between any check and the read cannot redirect or block the read; the
/// opened handle itself is verified to be a regular file (and not a reparse
/// point on Windows), and at most `MAX_SCRIPT_FILE_BYTES + 1` bytes are read
/// before the size check, so an oversized file cannot exhaust memory first.
pub fn read_script_file(path: &Path) -> Result<String, ExecError> {
    crate::exec::types::validate_path_not_empty_or_nul(path, "script file")?;
    if crate::exec::lock::has_trailing_dot_segment(path) {
        return Err(invalid(
            "script file path must not end with a trailing '.' segment",
        ));
    }
    let mut open_options = OpenOptions::new();
    open_options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        open_options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = open_options.open(path).map_err(|err| {
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return invalid("script file must be a regular file");
        }
        match err.kind() {
            io::ErrorKind::NotFound => ExecError::NotFound { source: err },
            io::ErrorKind::PermissionDenied => ExecError::PermissionDenied { source: err },
            _ => ExecError::Io {
                context: "open script file",
                source: err,
            },
        }
    })?;
    let meta = file.metadata().map_err(|err| ExecError::Io {
        context: "stat script file",
        source: err,
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("script file must be a regular file"));
        }
    }
    if !meta.is_file() {
        return Err(invalid("script file must be a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SCRIPT_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| ExecError::Io {
            context: "read script file",
            source: err,
        })?;
    if bytes.len() > MAX_SCRIPT_FILE_BYTES {
        return Err(invalid("script file exceeds maximum length"));
    }
    if bytes.contains(&0) {
        return Err(invalid("script source must not contain a NUL byte"));
    }
    String::from_utf8(bytes).map_err(|_| invalid("script file is not valid UTF-8"))
}

/// Executes the script file at `path` (regular file, bounded read) synchronously.
pub fn exec_script_file(
    path: &Path,
    options: &ScriptOptions,
) -> Result<ScriptExecution, ExecError> {
    let source = read_script_file(path)?;
    exec_script(&source, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::ExecErrorCode;

    #[test]
    fn parses_and_rejects() {
        assert!(parse_script("echo hi").is_ok());
        assert_eq!(
            parse_script("if (").unwrap_err().code(),
            ExecErrorCode::InvalidArgument
        );
        assert_eq!(
            parse_script("echo \0bad").unwrap_err().code(),
            ExecErrorCode::InvalidArgument
        );
    }

    #[test]
    fn validates_options() {
        let mut opts = ScriptOptions::default();
        opts.env.push(("BAD=KEY".into(), "x".into()));
        assert_eq!(
            opts.validate().unwrap_err().code(),
            ExecErrorCode::InvalidArgument
        );
        let opts = ScriptOptions {
            timeout: Some(Duration::ZERO),
            ..Default::default()
        };
        assert!(opts.validate().is_err());
        let opts = ScriptOptions {
            max_output_bytes: Some(MAX_OUTPUT_BYTES + 1),
            ..Default::default()
        };
        assert!(opts.validate().is_err());
    }

    #[test]
    fn runs_echo_capturing() {
        let out = exec_script("echo hello", &ScriptOptions::default()).expect("run");
        assert!(out.is_ok());
        assert_eq!(out.text().trim(), "hello");
    }

    #[test]
    fn limit_errors_are_distinct_and_not_output_too_large() {
        use neotales_exec_script::Error as ScriptError;
        let cases = [
            (
                ScriptError::LoopLimit,
                "script loop iteration limit exceeded",
            ),
            (
                ScriptError::IntermediateLimit,
                "script intermediate byte limit exceeded",
            ),
            (
                ScriptError::EnvironmentLimit,
                "script live environment byte limit exceeded",
            ),
            (
                ScriptError::WorkerLimit,
                "script pipeline worker limit exceeded",
            ),
        ];
        for (upstream, reason) in cases {
            let err = map_script_error(upstream, None);
            assert_eq!(err.code(), ExecErrorCode::InvalidArgument, "{reason}");
            assert!(
                err.to_string().contains(reason),
                "expected {reason:?} in {err}"
            );
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn env_base_isolates_from_ambient_host_env() {
        // SAFETY of the test itself: a uniquely named variable is set and
        // removed around one synchronous assertion.
        let key = "VAEL_SCRIPT_ENV_BASE_PROBE_7F3A";
        unsafe { std::env::set_var(key, "ambient-host-value") };
        let mut base = BTreeMap::new();
        base.insert(key.to_owned(), "worker-value".to_owned());
        let opts = ScriptOptions {
            env_base: Some(base),
            ..Default::default()
        };
        let out = exec_script("echo $VAEL_SCRIPT_ENV_BASE_PROBE_7F3A", &opts).expect("run");
        assert_eq!(out.text().trim(), "worker-value");
        let opts = ScriptOptions {
            env_base: Some(BTreeMap::new()),
            ..Default::default()
        };
        let out = exec_script("echo val=$VAEL_SCRIPT_ENV_BASE_PROBE_7F3A", &opts).expect("run");
        assert_eq!(out.text().trim(), "val=");
        unsafe { std::env::remove_var(key) };
    }

    #[test]
    fn read_script_file_rejects_symlink_and_oversized() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real.vrun");
        std::fs::write(&real, b"echo hi\n").expect("write");
        #[cfg(unix)]
        {
            let link = dir.path().join("link.vrun");
            std::os::unix::fs::symlink(&real, &link).expect("symlink");
            let err = read_script_file(&link).unwrap_err();
            assert_eq!(err.code(), ExecErrorCode::InvalidArgument);
        }
        let big = dir.path().join("big.vrun");
        let mut content = vec![b'a'; MAX_SCRIPT_FILE_BYTES + 1];
        content.extend_from_slice(b"\n");
        std::fs::write(&big, &content).expect("write big");
        let err = read_script_file(&big).unwrap_err();
        assert_eq!(err.code(), ExecErrorCode::InvalidArgument);
        // A trailing '.' segment is rejected before any open.
        let dotted = PathBuf::from(format!("{}/.", dir.path().display()));
        assert!(read_script_file(&dotted).is_err());
    }

    #[test]
    fn cancel_flag_short_circuits_before_run() {
        let opts = ScriptOptions {
            cancel: Some(Arc::new(AtomicBool::new(true))),
            ..Default::default()
        };
        let err = exec_script("echo never", &opts).unwrap_err();
        assert_eq!(err.code(), ExecErrorCode::Aborted);
    }
}
