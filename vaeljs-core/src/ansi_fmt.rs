//! Private host ops for `vael:ansi` and `vael:fmt` on V8.
//!
//! These ops back the host callbacks passed to the shared ECMAScript
//! installers in `vaeljs-builtins`:
//!
//! * `op_vael_ansi_fmt_get_env(name)` reads a validated environment variable for
//!   color-capability and `NO_COLOR`/`FORCE_COLOR` checks (`vael:ansi` and
//!   `vael:fmt`).
//! * `op_vael_ansi_is_stdout_tty()` reports whether standard output is a
//!   terminal (`vael:ansi`).
//! * `op_vael_fmt_write_stdout(text)` writes raw UTF-8 bytes directly to
//!   standard output without appending a newline (`vael:fmt`).

use deno_core::{OpState, op2, v8};

use crate::host_bridge::HostIoSinks;

/// Reads an environment variable by name, returning `undefined` when absent,
/// non-UTF-8, or invalid (empty, containing `'='`, or containing `'\0'`).
#[op2]
fn op_vael_ansi_fmt_get_env<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[string] name: String,
) -> v8::Local<'s, v8::Value> {
    if name.is_empty() || name.contains('=') || name.contains('\0') {
        return v8::undefined(scope).into();
    }
    // Permission gate: `vael:ansi`/`vael:fmt` env lookups go through
    // `env:read` in checked mode; denial reads as absent (fail closed).
    match state.try_borrow::<crate::perm_state::PermissionRuntimeState>() {
        Some(perm) if perm.is_unrestricted_fast_path() => {}
        Some(perm) => {
            let engine = std::sync::Arc::clone(&perm.engine);
            if crate::perm_state::check_env(
                &engine,
                vaeljs_module_policy::permissions::EnvVerb::Read,
                &name,
                "vael:ansi",
                "getEnv",
            )
            .is_err()
            {
                return v8::undefined(scope).into();
            }
        }
        None => return v8::undefined(scope).into(),
    }
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        return match store.vael_get(&name) {
            Some(value) => match v8::String::new(scope, &value) {
                Some(v8_str) => v8_str.into(),
                None => v8::undefined(scope).into(),
            },
            None => v8::undefined(scope).into(),
        };
    }
    match std::env::var(&name) {
        Ok(value) => match v8::String::new(scope, &value) {
            Some(v8_str) => v8_str.into(),
            None => v8::undefined(scope).into(),
        },
        Err(_) => v8::undefined(scope).into(),
    }
}

deno_core::extension!(
    vaeljs_ansi_fmt_env,
    ops = [op_vael_ansi_fmt_get_env],
    docs = "Private environment-lookup host op for `vael:ansi` and `vael:fmt`."
);

/// Reports whether the process standard output is connected to a terminal
/// (respecting [`crate::RuntimeOptions::with_force_tty`] and redirected sinks).
#[cfg(any(
    feature = "vael-ansi",
    feature = "vael-log",
    feature = "vael-trace",
    feature = "vael-metrics"
))]
#[op2(fast)]
fn op_vael_ansi_is_stdout_tty(state: &mut OpState) -> bool {
    use std::io::IsTerminal;
    if let Some(sinks) = state.try_borrow::<HostIoSinks>() {
        return sinks.is_stdout_tty();
    }
    std::io::stdout().is_terminal()
}

#[cfg(any(
    feature = "vael-ansi",
    feature = "vael-log",
    feature = "vael-trace",
    feature = "vael-metrics"
))]
deno_core::extension!(
    vaeljs_ansi,
    ops = [op_vael_ansi_is_stdout_tty],
    docs = "Private TTY detection host op for `vael:ansi` and telemetry modules."
);

/// Maps an I/O error to a stable short error code for the JavaScript boundary.
#[cfg(feature = "vael-fmt")]
fn io_error_code(error: &std::io::Error) -> &'static str {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::BrokenPipe => "EPIPE",
        ErrorKind::WouldBlock => "EWOULDBLOCK",
        ErrorKind::StorageFull => "ENOSPC",
        _ => match error.raw_os_error() {
            Some(28) => "ENOSPC",
            Some(32) => "EPIPE",
            _ => "EIO",
        },
    }
}

/// Writes bytes to a blocking stream with bounded `WouldBlock` retries.
#[cfg(feature = "vael-fmt")]
fn write_stream_checked<W: std::io::Write>(writer: &mut W, bytes: &[u8]) -> String {
    use std::io::ErrorKind;
    let mut pending = bytes;
    let mut would_block_retries = 0usize;
    while !pending.is_empty() {
        match writer.write(pending) {
            Ok(0) => return "EIO".to_string(),
            Ok(written) => pending = &pending[written..],
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                would_block_retries += 1;
                if would_block_retries > 1024 {
                    return "EWOULDBLOCK".to_string();
                }
                std::thread::yield_now();
            }
            Err(error) => return io_error_code(&error).to_string(),
        }
    }
    match writer.flush() {
        Ok(()) => String::new(),
        Err(error) => io_error_code(&error).to_string(),
    }
}

/// Writes raw UTF-8 bytes to the configured stdout sink (or standard output)
/// without appending a newline. Returns an empty string on success or a short
/// error code (`EPIPE`, `ENOSPC`, `EWOULDBLOCK`, `EIO`) the installer throws.
#[cfg(feature = "vael-fmt")]
#[op2]
#[string]
fn op_vael_fmt_write_stdout(state: &mut OpState, #[string] text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if let Some(sinks) = state.try_borrow::<HostIoSinks>() {
        return match sinks.write_stdout(text.as_bytes()) {
            Ok(()) => String::new(),
            Err(error) => io_error_code(&error).to_string(),
        };
    }
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    write_stream_checked(&mut handle, text.as_bytes())
}

/// Writes raw UTF-8 bytes to the configured stderr sink (or standard error)
/// without appending a newline.
#[cfg(feature = "vael-fmt")]
#[op2]
#[string]
fn op_vael_fmt_write_stderr(state: &mut OpState, #[string] text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    if let Some(sinks) = state.try_borrow::<HostIoSinks>() {
        return match sinks.write_stderr(text.as_bytes()) {
            Ok(()) => String::new(),
            Err(error) => io_error_code(&error).to_string(),
        };
    }
    let stderr = std::io::stderr();
    let mut handle = stderr.lock();
    write_stream_checked(&mut handle, text.as_bytes())
}

#[cfg(feature = "vael-fmt")]
deno_core::extension!(
    vaeljs_fmt,
    ops = [op_vael_fmt_write_stdout, op_vael_fmt_write_stderr],
    docs = "Private raw stdout host op for `vael:fmt`."
);
