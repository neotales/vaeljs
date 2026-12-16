//! Shared shell controller for full TTY, cooked TTY, and batch modes.

use std::fmt::Display;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use vaeljs_module_policy::repl::{
    Diagnostic, InterruptHandle, JoinMode, Origin, Palette, PreparedTurn, Probe, REPL_ERROR,
    REPL_INCOMPLETE, REPL_SESSION_LIMIT, REPL_SYNTAX, Session, SyntaxMode, TurnDisposition,
    TurnOptions, TurnOutcome, parse_completion_context, validate_completion_result,
};

use crate::os::dirs::DirEnv;
use crate::os::signals::{Signal, Subscription, subscribe as subscribe_signal};

use super::commands::{
    CommandError, DotCommand, LoadOutcome, REPL_TTY_REQUIRED, Transcript, help_text,
    is_standalone_break, load_source_file, parse_command_line, save_transcript,
};
use super::editor::{EditMode, Editor, Effect};
use super::history::{HistoryChoice, HistoryStore};
use super::keys::{InputEvent, Key, KeyDecoder, MAX_EDIT_BYTES};
use super::render::{
    ColorEnv, DEFAULT_COLUMNS, build_prompt, clamp_columns, render_line, sanitize_terminal_text,
    strip_allowlisted_sgr, style_enabled, style_text,
};
use super::terminal::{self, ReadEvent, TerminalState};
use super::{RunError, RunOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Batch,
    Cooked,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiSink {
    Stderr,
    Stdout,
}

/// Shared interrupt routing state consulted by the reader and signal callbacks.
struct Router {
    editing: AtomicBool,
    running: Mutex<Option<InterruptHandle>>,
    pending_edit_ctrlc: AtomicBool,
    terminate: AtomicBool,
    overflow: AtomicBool,
    io_error: AtomicBool,
    epoch: AtomicU64,
}

impl Router {
    fn new() -> Self {
        Self {
            editing: AtomicBool::new(false),
            running: Mutex::new(None),
            pending_edit_ctrlc: AtomicBool::new(false),
            terminate: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            io_error: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
        }
    }

    fn set_editing(&self, editing: bool) {
        self.editing.store(editing, Ordering::Release);
    }

    fn begin_running(&self, handle: InterruptHandle) {
        {
            let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(handle);
        }
        self.editing.store(false, Ordering::Release);
    }

    fn end_running(&self) {
        let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        guard.take();
    }

    fn interrupt_running(&self) -> bool {
        let handle = {
            let guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
            guard.clone()
        };
        if let Some(handle) = handle {
            handle.interrupt();
            true
        } else {
            false
        }
    }

    fn route_ctrl_c(&self) {
        if !self.interrupt_running() {
            self.pending_edit_ctrlc.store(true, Ordering::Release);
        }
    }
}

struct FullMessage {
    epoch: u64,
    event: InputEvent,
}

struct FullReader {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl FullReader {
    fn signal_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    fn join(&mut self) {
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    fn stop_and_join(&mut self) {
        self.signal_stop();
        self.join();
    }
}

impl Drop for FullReader {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

enum WaitEvent {
    Event(InputEvent),
    Overflow,
    EditInterrupt,
    Resize,
    Eof,
    Terminate,
    IoError,
}

struct CompletionState {
    text: String,
    cursor: usize,
    candidates: Vec<String>,
}

/// Owns one shell session and its factory for reset generations.
pub(crate) struct Controller<S, F, E>
where
    S: Session,
    S::Error: Display,
    F: FnMut() -> Result<S, E>,
    E: Display,
{
    session: Option<S>,
    factory: F,
    options: RunOptions,
    mode: Mode,
    ui_sink: Option<UiSink>,
    terminal: Option<TerminalState>,
    history: HistoryStore,
    transcript: Transcript,
    palette: Palette,
    style_allowed: bool,
    columns: usize,
    last_columns: usize,
    last_size_check: Instant,
    editor: Editor,
    batch_buffer: String,
    batch_join: JoinMode,
    had_error: bool,
    generation: u64,
    turn_counter: u64,
    completion_state: Option<CompletionState>,
    router: Arc<Router>,
    receiver: Option<Receiver<FullMessage>>,
    reader: Option<FullReader>,
    subscriptions: Vec<Subscription>,
    cleaned: bool,
}

impl<S, F, E> Controller<S, F, E>
where
    S: Session,
    S::Error: Display,
    F: FnMut() -> Result<S, E>,
    E: Display,
{
    pub(crate) fn new(options: RunOptions, session: S, factory: F) -> Result<Self, RunError> {
        let stdin_tty = io::stdin().is_terminal();
        let stdout_tty = io::stdout().is_terminal();
        let stderr_tty = io::stderr().is_terminal();
        let mut ui_sink = if stderr_tty {
            Some(UiSink::Stderr)
        } else if stdout_tty {
            Some(UiSink::Stdout)
        } else {
            None
        };
        let term_dumb = std::env::var_os("TERM").is_some_and(|value| value == "dumb");
        let router = Arc::new(Router::new());
        let mut mode = Mode::Cooked;
        let mut terminal = None;
        let mut subscriptions = Vec::new();
        if !stdin_tty {
            mode = Mode::Batch;
            ui_sink = None;
        } else if ui_sink.is_some() && !term_dumb && terminal::supported() {
            let ui_stderr = matches!(ui_sink, Some(UiSink::Stderr));
            let signal_subscriptions = subscribe_full_signals(&router);
            if let Ok(state) = TerminalState::enter(ui_stderr) {
                mode = Mode::Full;
                terminal = Some(state);
                subscriptions = signal_subscriptions;
            }
        }

        let palette = {
            let palette = session.metadata().palette.clone();
            if palette.is_allowlisted() {
                palette
            } else {
                Palette::allowlisted()
            }
        };
        let color_env = ColorEnv::from_process();
        let style_allowed = style_enabled(
            options.no_color,
            mode == Mode::Full,
            ui_sink.is_some(),
            &color_env,
        );

        let history_choice = if mode == Mode::Batch || (mode == Mode::Cooked && ui_sink.is_none()) {
            HistoryChoice::Disabled
        } else {
            options.history.clone()
        };
        let history = HistoryStore::open(&DirEnv::host(), &history_choice, &options.cwd);

        let raw_columns = if mode == Mode::Batch {
            DEFAULT_COLUMNS
        } else if ui_sink.is_some() {
            let (cols, _) = terminal::terminal_size(matches!(ui_sink, Some(UiSink::Stderr)));
            cols
        } else {
            DEFAULT_COLUMNS
        };
        let columns = clamp_columns(raw_columns);

        let mut controller = Self {
            session: Some(session),
            factory,
            options,
            mode,
            ui_sink,
            terminal,
            history,
            transcript: Transcript::new(),
            palette,
            style_allowed,
            columns,
            last_columns: raw_columns,
            last_size_check: Instant::now(),
            editor: Editor::new(),
            batch_buffer: String::new(),
            batch_join: JoinMode::WithNewline,
            had_error: false,
            generation: 1,
            turn_counter: 0,
            completion_state: None,
            router,
            receiver: None,
            reader: None,
            subscriptions,
            cleaned: false,
        };
        if controller.mode == Mode::Full {
            controller.setup_full()?;
        }
        Ok(controller)
    }

    fn session(&self) -> &S {
        self.session.as_ref().expect("shell session is present")
    }

    fn session_mut(&mut self) -> &mut S {
        self.session.as_mut().expect("shell session is present")
    }

    fn setup_full(&mut self) -> Result<(), RunError> {
        let (sender, receiver) = mpsc::sync_channel::<FullMessage>(256);
        let stop = Arc::new(AtomicBool::new(false));
        let router = Arc::clone(&self.router);
        let thread_stop = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("vaeljs-repl-input".to_string())
            .spawn(move || reader_loop(sender, thread_stop, router))
            .map_err(|error| {
                RunError::Startup(format!("cannot start REPL input reader: {error}"))
            })?;
        self.receiver = Some(receiver);
        self.reader = Some(FullReader {
            stop,
            join: Some(join),
        });
        Ok(())
    }

    pub(crate) fn run(mut self) -> Result<i32, RunError> {
        if let Some(warning) = self.history.take_warning() {
            let _ = self.print_warning(&warning);
        }
        let result = match self.mode {
            Mode::Batch => self.run_batch(),
            Mode::Cooked => self.run_cooked(),
            Mode::Full => self.run_full(),
        };
        let cleanup_error = self.cleanup();
        match result {
            Ok(code) => {
                if let Some(error) = cleanup_error {
                    let message = format!("REPL terminal cleanup error: {}\n", error.kind());
                    let _ = io::stderr().write_all(message.as_bytes());
                }
                Ok(code)
            }
            Err(error) => Err(error),
        }
    }

    fn cleanup(&mut self) -> Option<io::Error> {
        if self.cleaned {
            return None;
        }
        self.cleaned = true;
        self.router.set_editing(false);
        if let Some(reader) = self.reader.as_ref() {
            reader.signal_stop();
        }
        let terminal_error = if let Some(mut terminal) = self.terminal.take() {
            terminal.finish().err()
        } else {
            None
        };
        if let Some(mut reader) = self.reader.take() {
            reader.join();
        }
        self.history.flush();
        if let Some(warning) = self.history.take_warning() {
            let message = format!("{}\n", sanitize_terminal_text(&warning));
            let _ = io::stderr().write_all(message.as_bytes());
        }
        self.subscriptions.clear();
        terminal_error
    }

    fn write_stdout_bytes(&mut self, bytes: &[u8]) -> Result<(), RunError> {
        let mut out = io::stdout();
        out.write_all(bytes)
            .and_then(|()| out.flush())
            .map_err(|error| RunError::Fatal(format!("REPL output error: {}", error.kind())))
    }

    fn write_stderr_bytes(&mut self, bytes: &[u8]) -> Result<(), RunError> {
        let mut err = io::stderr();
        err.write_all(bytes)
            .and_then(|()| err.flush())
            .map_err(|error| RunError::Fatal(format!("REPL diagnostic error: {}", error.kind())))
    }

    fn write_ui_bytes(&mut self, bytes: &[u8]) -> Result<(), RunError> {
        match self.ui_sink {
            Some(UiSink::Stderr) => self.write_stderr_bytes(bytes),
            Some(UiSink::Stdout) => self.write_stdout_bytes(bytes),
            None => Ok(()),
        }
    }

    fn print_warning(&mut self, message: &str) -> Result<(), RunError> {
        let sanitized = sanitize_terminal_text(message);
        let message = sanitized.as_str();
        let rendered = if self.style_allowed {
            style_text(
                true,
                &self.palette.yellow.open,
                &self.palette.yellow.close,
                message,
            )
        } else {
            message.to_string()
        };
        self.write_stderr_bytes(rendered.as_bytes())?;
        self.write_stderr_bytes(b"\n")
    }

    fn report_error_text(&mut self, text: &str) -> Result<(), RunError> {
        let sanitized = sanitize_terminal_text(text);
        let text = sanitized.as_str();
        let rendered = if self.style_allowed {
            style_text(
                true,
                &self.palette.magenta.open,
                &self.palette.magenta.close,
                text,
            )
        } else {
            text.to_string()
        };
        self.write_stderr_bytes(rendered.as_bytes())?;
        self.write_stderr_bytes(b"\n")
    }

    fn report_diagnostic(&mut self, diagnostic: &Diagnostic) -> Result<(), RunError> {
        let text = format_diagnostic(diagnostic);
        self.report_error_text(&text)
    }

    fn record_history(&mut self, source: &str) -> Result<(), RunError> {
        if self.mode == Mode::Batch {
            return Ok(());
        }
        self.history.record(source);
        if let Some(warning) = self.history.take_warning() {
            self.print_warning(&warning)?;
        }
        Ok(())
    }

    fn final_status(&self) -> i32 {
        if let Some(code) = self.session().exit_code() {
            return code & 0xff;
        }
        if self.mode == Mode::Batch && self.had_error {
            1
        } else {
            0
        }
    }

    fn reset_realm(&mut self) -> Result<(), RunError> {
        self.session.take();
        let session = (self.factory)().map_err(|error| RunError::Fatal(error.to_string()))?;
        self.session = Some(session);
        self.generation = self.generation.saturating_add(1);
        self.turn_counter = 0;
        self.transcript.clear();
        self.editor.reset_primary();
        self.batch_buffer.clear();
        self.batch_join = JoinMode::WithNewline;
        self.completion_state = None;
        let palette = self.session().metadata().palette.clone();
        if palette.is_allowlisted() {
            self.palette = palette;
        }
        self.router.epoch.fetch_add(1, Ordering::AcqRel);
        self.router
            .pending_edit_ctrlc
            .store(false, Ordering::Release);
        self.router.overflow.store(false, Ordering::Release);
        if let Some(receiver) = &self.receiver {
            while receiver.try_recv().is_ok() {}
        }
        Ok(())
    }

    fn default_origin(&self) -> Origin {
        let display = self.options.cwd.join(format!(
            "[repl-{}-{}].vts",
            self.generation, self.turn_counter
        ));
        Origin::new(display, SyntaxMode::TypeScript, self.options.cwd.clone())
    }

    fn execute_command(&mut self, command: DotCommand) -> Result<Option<i32>, RunError> {
        match command {
            DotCommand::Help => {
                let text = help_text();
                if self.style_allowed {
                    let open = self.palette.magenta.open.clone();
                    let close = self.palette.magenta.close.clone();
                    let mut out = String::new();
                    for line in text.lines() {
                        if let Some(rest) = line.strip_prefix("  .")
                            && let Some((name, tail)) = rest.split_once(' ')
                        {
                            out.push_str(&format!("  {open}.{name}{close}{tail}\n"));
                        } else {
                            out.push_str(line);
                            out.push('\n');
                        }
                    }
                    self.write_stdout_bytes(out.as_bytes())?;
                } else {
                    self.write_stdout_bytes(text.as_bytes())?;
                }
                Ok(None)
            }
            DotCommand::Exit => Ok(Some(self.final_status())),
            DotCommand::Clear => {
                self.reset_realm()?;
                Ok(None)
            }
            DotCommand::Break => {
                self.editor.reset_primary();
                self.batch_buffer.clear();
                self.batch_join = JoinMode::WithNewline;
                self.completion_state = None;
                Ok(None)
            }
            DotCommand::Editor => {
                if self.mode != Mode::Full {
                    let text = format!("{REPL_TTY_REQUIRED}: .editor requires a full TTY terminal");
                    self.report_error_text(&text)?;
                    if self.mode == Mode::Batch {
                        self.had_error = true;
                    }
                    return Ok(None);
                }
                self.editor.enter_editor();
                self.completion_state = None;
                Ok(None)
            }
            DotCommand::Load(path) => {
                let cwd = self.options.cwd.clone();
                match load_source_file(&cwd, &path) {
                    LoadOutcome::Error(message) => {
                        self.report_error_text(&message)?;
                        if self.mode == Mode::Batch {
                            self.had_error = true;
                        }
                        Ok(None)
                    }
                    LoadOutcome::Loaded(loaded) => {
                        let origin =
                            Origin::new(loaded.display_path, loaded.syntax, loaded.base_dir);
                        self.submit_forced(loaded.source, origin, false)
                    }
                }
            }
            DotCommand::Save(path) => {
                let cwd = self.options.cwd.clone();
                match save_transcript(&cwd, &path, &self.transcript) {
                    Ok(()) => Ok(None),
                    Err(error) => {
                        self.report_error_text(&error.render())?;
                        if self.mode == Mode::Batch {
                            self.had_error = true;
                        }
                        Ok(None)
                    }
                }
            }
            DotCommand::Modules => {
                let modules = self.session().metadata().modules.clone();
                let mut out = String::new();
                for module in modules {
                    out.push_str(&module);
                    out.push('\n');
                }
                if !out.is_empty() {
                    self.write_stdout_bytes(out.as_bytes())?;
                }
                Ok(None)
            }
        }
    }

    fn submit_forced(
        &mut self,
        source: String,
        origin: Origin,
        record_history: bool,
    ) -> Result<Option<i32>, RunError> {
        let probe = {
            let session = self.session();
            session.prepare(&source, origin.clone())
        };
        match probe {
            Probe::Empty => Ok(None),
            Probe::More(continuation) => {
                let mut diagnostic =
                    Diagnostic::new(REPL_INCOMPLETE, "incomplete input at end of input")
                        .with_origin(origin.display_path.display().to_string());
                if let (Some(line), Some(column)) =
                    (continuation.open_line, continuation.open_column)
                {
                    diagnostic = diagnostic.with_position(line, column);
                }
                self.report_diagnostic(&diagnostic)?;
                if self.mode == Mode::Batch {
                    self.had_error = true;
                }
                if record_history {
                    self.record_history(&source)?;
                }
                Ok(None)
            }
            Probe::Invalid(diagnostic) => {
                self.report_diagnostic(&diagnostic)?;
                if self.mode == Mode::Batch {
                    self.had_error = true;
                }
                if record_history {
                    self.record_history(&source)?;
                }
                Ok(None)
            }
            Probe::Ready(prepared) => {
                self.turn_counter = self.turn_counter.saturating_add(1);
                if record_history {
                    self.record_history(prepared.original_source())?;
                }
                self.evaluate_ready(prepared)
            }
        }
    }

    fn apply_outcome(
        &mut self,
        outcome: TurnOutcome,
        original_source: Option<&str>,
    ) -> Result<Option<i32>, RunError> {
        let TurnOutcome {
            disposition,
            diagnostics,
        } = outcome;
        match disposition {
            TurnDisposition::Value(text, _role) => {
                let rendered = if self.style_allowed {
                    text
                } else {
                    strip_allowlisted_sgr(&text)
                };
                self.write_stdout_bytes(rendered.as_bytes())?;
                self.write_stdout_bytes(b"\n")?;
                if let Some(source) = original_source {
                    self.transcript.record(source);
                }
            }
            TurnDisposition::Thrown(diagnostic) => {
                self.report_diagnostic(&diagnostic)?;
                if self.mode == Mode::Batch {
                    self.had_error = true;
                }
            }
            TurnDisposition::Invalid(diagnostic) => {
                self.report_diagnostic(&diagnostic)?;
                if self.mode == Mode::Batch {
                    self.had_error = true;
                }
            }
            TurnDisposition::Exited(code) => {
                return Ok(Some(code & 0xff));
            }
            TurnDisposition::Interrupted => {
                if self.mode == Mode::Batch {
                    return Ok(Some(130));
                }
                self.write_stderr_bytes(b"Interrupted; session reset.\n")?;
                self.reset_realm()?;
            }
            TurnDisposition::ResetRequired(diagnostic) => {
                self.report_diagnostic(&diagnostic)?;
                if self.mode == Mode::Batch {
                    return Ok(Some(1));
                }
                self.reset_realm()?;
            }
        }
        for diagnostic in &diagnostics {
            self.report_diagnostic(diagnostic)?;
            if self.mode == Mode::Batch {
                self.had_error = true;
            }
        }
        Ok(None)
    }

    fn install_eval_subscriptions(
        &self,
        handle: &InterruptHandle,
        terminated: &Arc<AtomicBool>,
    ) -> Vec<Subscription> {
        let mut subscriptions = Vec::new();
        let batch = self.mode == Mode::Batch;
        {
            let handle = handle.clone();
            let terminated = Arc::clone(terminated);
            if let Ok(sub) = subscribe_signal(
                Signal::SigInt,
                Arc::new(move |_signal| {
                    if batch {
                        terminated.store(true, Ordering::Release);
                    }
                    handle.interrupt();
                }),
            ) {
                subscriptions.push(sub);
            }
        }
        for signal in [Signal::SigTerm, Signal::SigHup, Signal::SigQuit] {
            let handle = handle.clone();
            let terminated = Arc::clone(terminated);
            if let Ok(sub) = subscribe_signal(
                signal,
                Arc::new(move |_signal| {
                    terminated.store(true, Ordering::Release);
                    handle.interrupt();
                }),
            ) {
                subscriptions.push(sub);
            }
        }
        subscriptions
    }

    fn evaluate_ready(&mut self, prepared: PreparedTurn) -> Result<Option<i32>, RunError> {
        if prepared.module_path().exists() {
            let diagnostic =
                Diagnostic::new(REPL_SESSION_LIMIT, "synthetic module path already exists")
                    .with_origin(prepared.origin().display_path.display().to_string());
            self.report_diagnostic(&diagnostic)?;
            if self.mode == Mode::Batch {
                self.had_error = true;
            }
            return Ok(None);
        }
        let original_source = prepared.original_source().to_owned();
        let options = TurnOptions {
            interactive: self.mode != Mode::Batch,
            columns: self.columns,
        };
        let handle = self.session().interrupt_handle();
        let result = if self.mode == Mode::Full {
            self.router.begin_running(handle.clone());
            let result = self.session_mut().evaluate(prepared, options);
            self.router.end_running();
            if let Some(receiver) = &self.receiver {
                while receiver.try_recv().is_ok() {}
            }
            if self.router.terminate.load(Ordering::Acquire) {
                return Ok(Some(130));
            }
            result
        } else {
            let terminated = Arc::new(AtomicBool::new(false));
            let subscriptions = self.install_eval_subscriptions(&handle, &terminated);
            let result = self.session_mut().evaluate(prepared, options);
            drop(subscriptions);
            if terminated.load(Ordering::Acquire) {
                return Ok(Some(130));
            }
            result
        };
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => return Err(RunError::Fatal(error.to_string())),
        };
        self.apply_outcome(outcome, Some(&original_source))
    }

    fn probe_physical_candidate(
        &mut self,
        candidate: String,
        batch: bool,
    ) -> Result<LineOutcome, RunError> {
        let origin = self.default_origin();
        let probe = {
            let session = self.session();
            session.prepare(&candidate, origin.clone())
        };
        match probe {
            Probe::Empty => {
                self.batch_buffer.clear();
                self.batch_join = JoinMode::WithNewline;
                Ok(LineOutcome::Continue)
            }
            Probe::More(continuation) => {
                self.batch_buffer = candidate;
                self.batch_join = continuation.join;
                Ok(LineOutcome::Continue)
            }
            Probe::Invalid(diagnostic) => {
                self.report_diagnostic(&diagnostic)?;
                if batch {
                    self.had_error = true;
                }
                self.record_history(&candidate)?;
                self.batch_buffer.clear();
                self.batch_join = JoinMode::WithNewline;
                Ok(LineOutcome::Continue)
            }
            Probe::Ready(prepared) => {
                self.batch_buffer.clear();
                self.batch_join = JoinMode::WithNewline;
                self.turn_counter = self.turn_counter.saturating_add(1);
                self.record_history(prepared.original_source())?;
                match self.evaluate_ready(prepared)? {
                    Some(code) => Ok(LineOutcome::Exit(code)),
                    None => Ok(LineOutcome::Continue),
                }
            }
        }
    }

    fn process_physical_line(&mut self, line: &str) -> Result<LineOutcome, RunError> {
        let batch = self.mode == Mode::Batch;
        if !self.batch_buffer.is_empty() {
            if is_standalone_break(line) {
                self.batch_buffer.clear();
                self.batch_join = JoinMode::WithNewline;
                return Ok(LineOutcome::Continue);
            }
            let candidate = match self.batch_join {
                JoinMode::WithNewline => format!("{}\n{}", self.batch_buffer, line),
                JoinMode::WithoutNewline => format!("{}{}", self.batch_buffer, line),
            };
            return self.probe_physical_candidate(candidate, batch);
        }
        if let Some(parsed) = parse_command_line(line) {
            match parsed {
                Ok(command) => {
                    if let Some(code) = self.execute_command(command)? {
                        return Ok(LineOutcome::Exit(code));
                    }
                    return Ok(LineOutcome::Continue);
                }
                Err(error) => {
                    self.report_command_error(error)?;
                    if batch {
                        self.had_error = true;
                    }
                    return Ok(LineOutcome::Continue);
                }
            }
        }
        self.probe_physical_candidate(line.to_string(), batch)
    }

    fn report_command_error(&mut self, error: CommandError) -> Result<(), RunError> {
        self.report_error_text(&error.render())
    }

    fn run_batch(&mut self) -> Result<i32, RunError> {
        let mut input = BufReader::new(io::stdin());
        loop {
            match read_physical_line(&mut input, MAX_EDIT_BYTES) {
                Ok(LineRead::Eof) => {
                    if !self.batch_buffer.is_empty() {
                        let source = std::mem::take(&mut self.batch_buffer);
                        self.batch_join = JoinMode::WithNewline;
                        let origin = self.default_origin();
                        if let Some(code) = self.submit_forced(source, origin, false)? {
                            return Ok(code);
                        }
                    }
                    return Ok(self.final_status());
                }
                Ok(LineRead::Overlong) => {
                    self.batch_buffer.clear();
                    self.batch_join = JoinMode::WithNewline;
                    let diagnostic = Diagnostic::new(
                        REPL_SESSION_LIMIT,
                        "input line exceeds 256 KiB; turn discarded",
                    );
                    self.report_diagnostic(&diagnostic)?;
                    self.had_error = true;
                }
                Ok(LineRead::Line(bytes)) => {
                    let text = match String::from_utf8(bytes) {
                        Ok(text) => text,
                        Err(_) => {
                            self.batch_buffer.clear();
                            self.batch_join = JoinMode::WithNewline;
                            let diagnostic =
                                Diagnostic::new(REPL_SYNTAX, "input is not valid UTF-8");
                            self.report_diagnostic(&diagnostic)?;
                            self.had_error = true;
                            continue;
                        }
                    };
                    if let LineOutcome::Exit(code) = self.process_physical_line(&text)? {
                        return Ok(code);
                    }
                }
                Err(error) => {
                    return Err(RunError::Fatal(format!(
                        "REPL input error: {}",
                        error.kind()
                    )));
                }
            }
        }
    }

    fn run_cooked(&mut self) -> Result<i32, RunError> {
        let mut input = BufReader::new(io::stdin());
        loop {
            let prompt = if self.batch_buffer.is_empty() {
                "> "
            } else {
                "... "
            };
            self.write_ui_bytes(prompt.as_bytes())?;
            match read_physical_line(&mut input, MAX_EDIT_BYTES) {
                Ok(LineRead::Eof) => {
                    if !self.batch_buffer.is_empty() {
                        let source = std::mem::take(&mut self.batch_buffer);
                        self.batch_join = JoinMode::WithNewline;
                        let origin = self.default_origin();
                        if let Some(code) = self.submit_forced(source, origin, true)? {
                            return Ok(code);
                        }
                    }
                    return Ok(self.final_status());
                }
                Ok(LineRead::Overlong) => {
                    self.batch_buffer.clear();
                    self.batch_join = JoinMode::WithNewline;
                    let diagnostic = Diagnostic::new(
                        REPL_SESSION_LIMIT,
                        "input line exceeds 256 KiB; turn discarded",
                    );
                    self.report_diagnostic(&diagnostic)?;
                }
                Ok(LineRead::Line(bytes)) => {
                    let text = match String::from_utf8(bytes) {
                        Ok(text) => text,
                        Err(_) => {
                            self.batch_buffer.clear();
                            self.batch_join = JoinMode::WithNewline;
                            let diagnostic =
                                Diagnostic::new(REPL_SYNTAX, "input is not valid UTF-8");
                            self.report_diagnostic(&diagnostic)?;
                            continue;
                        }
                    };
                    if let LineOutcome::Exit(code) = self.process_physical_line(&text)? {
                        return Ok(code);
                    }
                }
                Err(error) => {
                    return Err(RunError::Fatal(format!(
                        "REPL input error: {}",
                        error.kind()
                    )));
                }
            }
        }
    }

    fn redraw_full(&mut self) -> Result<(), RunError> {
        let raw_columns = self
            .terminal
            .as_ref()
            .map_or(DEFAULT_COLUMNS, |state| state.size().0);
        self.last_columns = raw_columns;
        self.columns = clamp_columns(raw_columns);
        self.last_size_check = Instant::now();
        let (styled_prompt, plain_prompt) = build_prompt(
            &self.editor,
            &self.palette.green.open,
            &self.palette.green.close,
            self.style_allowed,
        );
        if self.style_allowed
            && let Some(terminal) = &mut self.terminal
        {
            terminal.mark_style_used();
        }
        let (line, cursor_column) =
            render_line(&self.editor, self.columns, &styled_prompt, &plain_prompt);
        let mut out = String::with_capacity(line.len() + 24);
        out.push_str("\r\x1b[2K");
        out.push_str(&line);
        out.push('\r');
        if cursor_column > 0 {
            out.push_str(&format!("\x1b[{cursor_column}C"));
        }
        self.write_ui_bytes(out.as_bytes())
    }

    fn wait_full_event(&mut self) -> WaitEvent {
        loop {
            if self.router.terminate.load(Ordering::Acquire) {
                return WaitEvent::Terminate;
            }
            if self.router.io_error.load(Ordering::Acquire) {
                return WaitEvent::IoError;
            }
            if self.router.overflow.swap(false, Ordering::AcqRel) {
                if let Some(receiver) = &self.receiver {
                    while receiver.try_recv().is_ok() {}
                }
                return WaitEvent::Overflow;
            }
            if self.router.pending_edit_ctrlc.swap(false, Ordering::AcqRel)
                && self.router.editing.load(Ordering::Acquire)
            {
                return WaitEvent::EditInterrupt;
            }
            if self.last_size_check.elapsed() >= Duration::from_millis(250) {
                self.last_size_check = Instant::now();
                let columns = self
                    .terminal
                    .as_ref()
                    .map_or(self.last_columns, |state| state.size().0);
                if columns != self.last_columns {
                    self.last_columns = columns;
                    self.columns = clamp_columns(columns);
                    return WaitEvent::Resize;
                }
            }
            let Some(receiver) = &self.receiver else {
                return WaitEvent::Eof;
            };
            match receiver.recv_timeout(Duration::from_millis(40)) {
                Ok(message) => {
                    if message.epoch != self.router.epoch.load(Ordering::Acquire) {
                        continue;
                    }
                    if !self.router.editing.load(Ordering::Acquire) {
                        continue;
                    }
                    return WaitEvent::Event(message.event);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if self.router.io_error.load(Ordering::Acquire) {
                        return WaitEvent::IoError;
                    }
                    return WaitEvent::Eof;
                }
            }
        }
    }

    fn submit_editor_primary(&mut self) -> Result<Option<i32>, RunError> {
        let source = self.editor.text.clone();
        let mode = self.editor.mode;
        if mode == EditMode::Normal
            && !self.editor.command_exempt
            && let Some(parsed) = parse_command_line(&source)
        {
            self.editor.reset_primary();
            self.completion_state = None;
            return match parsed {
                Ok(command) => self.execute_command(command),
                Err(error) => {
                    self.report_command_error(error)?;
                    Ok(None)
                }
            };
        }
        if mode == EditMode::Continuation && !self.editor.command_exempt {
            let last_line = source.rsplit('\n').next().unwrap_or(&source);
            if is_standalone_break(last_line) {
                self.editor.reset_primary();
                self.completion_state = None;
                return Ok(None);
            }
        }
        let origin = self.default_origin();
        let probe = {
            let session = self.session();
            session.prepare(&source, origin.clone())
        };
        match probe {
            Probe::Empty => {
                self.editor.reset_primary();
                self.completion_state = None;
                Ok(None)
            }
            Probe::More(continuation) => {
                if continuation.join == JoinMode::WithNewline {
                    self.editor.text.push('\n');
                }
                self.editor.cursor = self.editor.text.len();
                self.editor.mode = EditMode::Continuation;
                self.completion_state = None;
                Ok(None)
            }
            Probe::Invalid(diagnostic) => {
                self.report_diagnostic(&diagnostic)?;
                self.record_history(&source)?;
                self.editor.reset_primary();
                self.completion_state = None;
                Ok(None)
            }
            Probe::Ready(prepared) => {
                self.turn_counter = self.turn_counter.saturating_add(1);
                self.record_history(prepared.original_source())?;
                self.editor.reset_primary();
                self.completion_state = None;
                self.evaluate_ready(prepared)
            }
        }
    }

    fn handle_paste(&mut self, text: String, overflow: bool) -> Result<(), RunError> {
        if overflow
            || self.editor.text.len().saturating_add(text.len()) > MAX_EDIT_BYTES
            || !self.editor.insert_text(&text)
        {
            self.write_ui_bytes(b"\npaste discarded: exceeds input limit\n")?;
            return Ok(());
        }
        self.editor.command_exempt = true;
        self.completion_state = None;
        Ok(())
    }

    fn perform_completion(&mut self) -> Result<(), RunError> {
        let before_text = self.editor.text.clone();
        let cursor = self.editor.cursor;
        if let Some(state) = &self.completion_state
            && state.text == before_text
            && state.cursor == cursor
        {
            let candidates = state.candidates.clone();
            self.completion_state = None;
            return self.display_completions(&candidates);
        }
        self.completion_state = None;
        let Some(query) = parse_completion_context(&before_text, cursor) else {
            return Ok(());
        };
        let candidates = {
            let session = self.session();
            let raw = session.complete(&query).unwrap_or_default();
            validate_completion_result(&query, raw)
        };
        if candidates.is_empty() {
            return Ok(());
        }
        if query.range.start > cursor
            || query.range.end != cursor
            || !before_text.is_char_boundary(query.range.start)
            || !before_text.is_char_boundary(cursor)
        {
            return Ok(());
        }
        let start = query.range.start;
        let suffix = &before_text[cursor..];
        if candidates.len() == 1 {
            let candidate = &candidates[0];
            let insertion = completion_insertion(candidate, suffix);
            let cursor_after = start.saturating_add(candidate.len());
            let _ = self
                .editor
                .replace_range_checked(start, cursor, &insertion, cursor_after);
            return Ok(());
        }
        let prefix = longest_common_grapheme_prefix(&candidates);
        if prefix.len() > query.prefix.len() {
            let insertion = completion_insertion(&prefix, suffix);
            let cursor_after = start.saturating_add(prefix.len());
            let _ = self
                .editor
                .replace_range_checked(start, cursor, &insertion, cursor_after);
        }
        self.completion_state = Some(CompletionState {
            text: self.editor.text.clone(),
            cursor: self.editor.cursor,
            candidates,
        });
        Ok(())
    }

    fn sanitize_candidate(candidate: &str) -> String {
        let mut out = String::new();
        for ch in candidate.chars() {
            if ch.is_control() {
                out.push('?');
            } else {
                out.push(ch);
            }
        }
        out
    }

    fn display_completions(&mut self, candidates: &[String]) -> Result<(), RunError> {
        let mut out = String::from("\n");
        for (index, candidate) in candidates.iter().take(20).enumerate() {
            if index > 0 {
                out.push_str("  ");
            }
            out.push_str(&Self::sanitize_candidate(candidate));
        }
        out.push('\n');
        if candidates.len() > 20 {
            out.push_str(&format!("... and {} more\n", candidates.len() - 20));
        }
        self.write_ui_bytes(out.as_bytes())
    }

    fn run_full(&mut self) -> Result<i32, RunError> {
        loop {
            if self.router.terminate.load(Ordering::Acquire) {
                return Ok(130);
            }
            if self.router.io_error.load(Ordering::Acquire) {
                return Err(RunError::Fatal("REPL input error".into()));
            }
            self.router.set_editing(true);
            self.redraw_full()?;
            let event = self.wait_full_event();
            match event {
                WaitEvent::Event(InputEvent::Key(key)) => {
                    let mode_before = self.editor.mode;
                    let effect = {
                        let editor = &mut self.editor;
                        editor.handle_key(key, self.history.entries())
                    };
                    match effect {
                        Effect::None => {
                            if key == Key::Escape {
                                self.completion_state = None;
                            }
                            if key == Key::Enter && mode_before == EditMode::Editor {
                                self.write_ui_bytes(b"\n")?;
                            }
                        }
                        Effect::Submit => {
                            if mode_before == EditMode::Editor {
                                self.write_ui_bytes(b"\n")?;
                                let source = std::mem::take(&mut self.editor.text);
                                self.editor.reset_primary();
                                self.completion_state = None;
                                if !source.is_empty() {
                                    let origin = self.default_origin();
                                    if let Some(code) = self.submit_forced(source, origin, true)? {
                                        return Ok(code);
                                    }
                                }
                            } else {
                                self.write_ui_bytes(b"\n")?;
                                if let Some(code) = self.submit_editor_primary()? {
                                    return Ok(code);
                                }
                            }
                        }
                        Effect::Cancel => {
                            self.completion_state = None;
                            self.write_ui_bytes(b"^C\n")?;
                        }
                        Effect::CancelContinuation => {
                            self.completion_state = None;
                            self.write_ui_bytes(b"\n")?;
                        }
                        Effect::Eof => return Ok(self.final_status()),
                        Effect::Complete => {
                            self.perform_completion()?;
                        }
                        Effect::ClearScreen => {
                            self.write_ui_bytes(b"\x1b[2J\x1b[H")?;
                        }
                    }
                }
                WaitEvent::Event(InputEvent::Paste { text, overflow }) => {
                    self.handle_paste(text, overflow)?;
                }
                WaitEvent::Event(InputEvent::PasteAborted) => {
                    self.write_ui_bytes(b"\n")?;
                }
                WaitEvent::Event(InputEvent::Malformed) => {
                    self.write_ui_bytes(b"malformed input discarded\n")?;
                }
                WaitEvent::Overflow => {
                    self.editor.reset_primary();
                    self.completion_state = None;
                    self.write_ui_bytes(b"\ninput overflow; buffer discarded\n")?;
                }
                WaitEvent::EditInterrupt => {
                    let effect = {
                        let editor = &mut self.editor;
                        editor.handle_key(Key::CtrlC, self.history.entries())
                    };
                    self.completion_state = None;
                    if effect == Effect::Cancel {
                        self.write_ui_bytes(b"^C\n")?;
                    }
                }
                WaitEvent::Resize => {
                    self.completion_state = None;
                }
                WaitEvent::Eof => return Ok(self.final_status()),
                WaitEvent::Terminate => return Ok(130),
                WaitEvent::IoError => return Err(RunError::Fatal("REPL input error".into())),
            }
        }
    }
}

impl<S, F, E> Drop for Controller<S, F, E>
where
    S: Session,
    S::Error: Display,
    F: FnMut() -> Result<S, E>,
    E: Display,
{
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

enum LineOutcome {
    Continue,
    Exit(i32),
}

enum LineRead {
    Eof,
    Line(Vec<u8>),
    Overlong,
}

fn read_physical_line(input: &mut impl BufRead, max_bytes: usize) -> io::Result<LineRead> {
    let mut buffer = Vec::new();
    let mut overflow = false;
    let mut saw_any = false;
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            if !saw_any {
                return Ok(LineRead::Eof);
            }
            return Ok(if overflow {
                LineRead::Overlong
            } else {
                strip_trailing_cr(&mut buffer);
                LineRead::Line(buffer)
            });
        }
        let mut consumed = 0;
        while consumed < available.len() {
            let byte = available[consumed];
            consumed += 1;
            saw_any = true;
            if byte == b'\n' {
                input.consume(consumed);
                return Ok(if overflow {
                    LineRead::Overlong
                } else {
                    strip_trailing_cr(&mut buffer);
                    LineRead::Line(buffer)
                });
            }
            if !overflow {
                if buffer.len() + 1 > max_bytes {
                    overflow = true;
                    buffer.clear();
                } else {
                    buffer.push(byte);
                }
            }
        }
        input.consume(consumed);
    }
}

fn strip_trailing_cr(buffer: &mut Vec<u8>) {
    if buffer.last() == Some(&b'\r') {
        buffer.pop();
    }
}

fn format_diagnostic(diagnostic: &Diagnostic) -> String {
    let mut out = if diagnostic.code == REPL_ERROR {
        diagnostic.message.clone()
    } else {
        format!("{}: {}", diagnostic.code, diagnostic.message)
    };
    if let (Some(line), Some(column)) = (diagnostic.line, diagnostic.column) {
        out.push_str(&format!(" (line {line}, column {column})"));
    }
    if let Some(cause) = &diagnostic.cause
        && !out.contains(cause)
    {
        out.push_str(&format!(" ({cause})"));
    }
    if let Some(origin) = &diagnostic.origin
        && !origin.contains("[repl-")
    {
        out = format!("{origin}: {out}");
    }
    out
}

fn completion_insertion(candidate: &str, suffix: &str) -> String {
    let max_overlap = candidate.len().min(suffix.len());
    for overlap in (0..=max_overlap).rev() {
        if !candidate.is_char_boundary(candidate.len() - overlap)
            || !suffix.is_char_boundary(overlap)
        {
            continue;
        }
        if suffix[..overlap] == candidate[candidate.len() - overlap..] {
            return candidate[..candidate.len() - overlap].to_string();
        }
    }
    candidate.to_string()
}

fn longest_common_grapheme_prefix(candidates: &[String]) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let split: Vec<Vec<&str>> = candidates
        .iter()
        .map(|candidate| candidate.graphemes(true).collect())
        .collect();
    let Some(first_graphemes) = split.first() else {
        return String::new();
    };
    let min_len = split.iter().map(Vec::len).min().unwrap_or(0);
    let mut prefix = String::new();
    for (index, grapheme) in first_graphemes.iter().enumerate().take(min_len) {
        if split
            .iter()
            .skip(1)
            .all(|candidate| candidate.get(index) == Some(grapheme))
        {
            prefix.push_str(grapheme);
        } else {
            break;
        }
    }
    prefix
}

fn subscribe_full_signals(router: &Arc<Router>) -> Vec<Subscription> {
    let mut subscriptions = Vec::new();
    let router_ctrlc = Arc::clone(router);
    if let Ok(sub) = subscribe_signal(
        Signal::SigInt,
        Arc::new(move |_signal| {
            router_ctrlc.route_ctrl_c();
        }),
    ) {
        subscriptions.push(sub);
    }
    for signal in [Signal::SigTerm, Signal::SigHup, Signal::SigQuit] {
        let router = Arc::clone(router);
        if let Ok(sub) = subscribe_signal(
            signal,
            Arc::new(move |_signal| {
                router.terminate.store(true, Ordering::Release);
                let _ = router.interrupt_running();
            }),
        ) {
            subscriptions.push(sub);
        }
    }
    subscriptions
}

fn reader_loop(sender: SyncSender<FullMessage>, stop: Arc<AtomicBool>, router: Arc<Router>) {
    let mut decoder = KeyDecoder::new();
    let mut input_reader = terminal::InputReader::new();
    let mut overflow_latched = false;
    let mut last_byte = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        match input_reader.read_raw(20, &stop) {
            ReadEvent::Bytes(bytes) => {
                last_byte = Instant::now();
                let mut events = Vec::new();
                decoder.feed(&bytes, &mut events);
                if !dispatch_events(&router, &sender, &mut overflow_latched, events) {
                    break;
                }
            }
            ReadEvent::Timeout => {
                if last_byte.elapsed() >= Duration::from_millis(40) {
                    let mut events = Vec::new();
                    decoder.flush_timeout(&mut events);
                    if !events.is_empty() {
                        last_byte = Instant::now();
                        if !dispatch_events(&router, &sender, &mut overflow_latched, events) {
                            break;
                        }
                    }
                }
            }
            ReadEvent::Eof => {
                let mut events = Vec::new();
                decoder.finish(&mut events);
                let _ = dispatch_events(&router, &sender, &mut overflow_latched, events);
                if !router.editing.load(Ordering::Acquire) {
                    router.terminate.store(true, Ordering::Release);
                    let _ = router.interrupt_running();
                }
                break;
            }
            ReadEvent::Error => {
                router.io_error.store(true, Ordering::Release);
                break;
            }
        }
    }
}

fn dispatch_events(
    router: &Arc<Router>,
    sender: &SyncSender<FullMessage>,
    overflow_latched: &mut bool,
    events: Vec<InputEvent>,
) -> bool {
    for event in events {
        if matches!(event, InputEvent::Key(Key::CtrlC)) {
            if !router.interrupt_running()
                && router.editing.load(Ordering::Acquire)
                && !*overflow_latched
                && !send_one(router, sender, event, overflow_latched)
            {
                return false;
            }
            continue;
        }
        if !router.editing.load(Ordering::Acquire) {
            continue;
        }
        if *overflow_latched {
            if matches!(event, InputEvent::Key(Key::Enter)) {
                *overflow_latched = false;
            }
            continue;
        }
        if !send_one(router, sender, event, overflow_latched) {
            return false;
        }
    }
    true
}

fn send_one(
    router: &Arc<Router>,
    sender: &SyncSender<FullMessage>,
    event: InputEvent,
    overflow_latched: &mut bool,
) -> bool {
    let epoch = router.epoch.load(Ordering::Acquire);
    match sender.try_send(FullMessage { epoch, event }) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            *overflow_latched = true;
            router.overflow.store(true, Ordering::Release);
            true
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}
