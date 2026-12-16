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

/// Writes raw UTF-8 bytes directly to the configured stdout sink (or standard
/// output) without appending a newline, retrying `WouldBlock` and `Interrupted`
/// and flushing before return.
#[cfg(feature = "vael-fmt")]
#[op2(fast)]
fn op_vael_fmt_write_stdout(state: &mut OpState, #[string] text: &str) {
    use std::io::{ErrorKind, Write};

    if text.is_empty() {
        return;
    }
    if let Some(sinks) = state.try_borrow::<HostIoSinks>() {
        let _ = sinks.write_stdout(text.as_bytes());
        return;
    }
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let mut pending = text.as_bytes();
    while !pending.is_empty() {
        match handle.write(pending) {
            Ok(0) => break,
            Ok(written) => pending = &pending[written..],
            Err(error) if error.kind() == ErrorKind::WouldBlock => std::thread::yield_now(),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let _ = handle.flush();
}

#[cfg(feature = "vael-fmt")]
deno_core::extension!(
    vaeljs_fmt,
    ops = [op_vael_fmt_write_stdout],
    docs = "Private raw stdout host op for `vael:fmt`."
);
