// Unix pseudo-terminal harness and real-binary REPL tests.
//
// Included by both CLI test crates with per-binary BIN and PROG.

use std::fs;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

const PROMPT: &[u8] = b"\x1b[2K> \r\x1b[2C";
const CONT_PROMPT: &[u8] = b"\x1b[2K... \r\x1b[4C";
const EDITOR_PROMPT: &[u8] = b"\x1b[2Kedit> \r\x1b[6C";

#[derive(Clone, Debug, PartialEq, Eq)]
struct TermiosSnapshot {
    iflag: libc::tcflag_t,
    oflag: libc::tcflag_t,
    cflag: libc::tcflag_t,
    lflag: libc::tcflag_t,
    cc: Vec<libc::cc_t>,
}

fn snapshot_termios(fd: RawFd, stage: &str) -> TermiosSnapshot {
    let mut term = unsafe { std::mem::zeroed::<libc::termios>() };
    let result = unsafe { libc::tcgetattr(fd, &mut term) };
    assert_eq!(
        result,
        0,
        "{stage}: tcgetattr failed: {}",
        std::io::Error::last_os_error()
    );
    TermiosSnapshot {
        iflag: term.c_iflag,
        oflag: term.c_oflag,
        cflag: term.c_cflag,
        lflag: term.c_lflag,
        cc: term.c_cc.to_vec(),
    }
}

fn set_winsize(fd: RawFd, columns: u16, rows: u16) {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    assert_eq!(
        unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) },
        0,
        "TIOCSWINSZ failed: {}",
        std::io::Error::last_os_error()
    );
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn isolated_dir() -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::create_dir_all(dir.path().join("home")).expect("home");
    dir
}

fn base_command(dir: &TempDir) -> Command {
    let mut command = Command::new(BIN);
    command
        .current_dir(dir.path())
        .env_remove("VAELJS_ALLOW_REMOTE")
        .env_remove("VAELJS_NODE_GLOBALS")
        .env_remove("VAEL_REPL_HISTORY")
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env("HOME", dir.path().join("home"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .env("TERM", "xterm");
    command
}

fn dup_cloexec(fd: RawFd) -> OwnedFd {
    let duplicated = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    assert!(
        duplicated >= 0,
        "dup cloexec failed: {}",
        std::io::Error::last_os_error()
    );
    unsafe { OwnedFd::from_raw_fd(duplicated) }
}

fn mark_cloexec(fd: RawFd) {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert!(
        flags >= 0,
        "fcntl F_GETFD failed: {}",
        std::io::Error::last_os_error()
    );
    assert_eq!(
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) },
        0,
        "fcntl F_SETFD failed: {}",
        std::io::Error::last_os_error()
    );
}

fn stdio_from_fd(fd: RawFd) -> Stdio {
    let owned = dup_cloexec(fd);
    Stdio::from(File::from(owned))
}

struct PtySession {
    master: OwnedFd,
    slave: OwnedFd,
    child: Child,
    buffer: Vec<u8>,
    position: usize,
    original_termios: TermiosSnapshot,
    label: String,
}

impl PtySession {
    fn spawn(dir: &TempDir, args: &[&str], extra_env: &[(&str, &str)], columns: u16) -> Self {
        let mut master: RawFd = -1;
        let mut slave: RawFd = -1;
        let result = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(
            result,
            0,
            "openpty failed: {}",
            std::io::Error::last_os_error()
        );
        assert!(master >= 0 && slave >= 0, "openpty returned invalid descriptors");
        mark_cloexec(master);
        mark_cloexec(slave);
        let master = unsafe { OwnedFd::from_raw_fd(master) };
        let slave = unsafe { OwnedFd::from_raw_fd(slave) };
        set_winsize(master.as_raw_fd(), columns, 24);
        let original_termios = snapshot_termios(slave.as_raw_fd(), "original");
        let child_stdin = stdio_from_fd(slave.as_raw_fd());
        let child_stdout = stdio_from_fd(slave.as_raw_fd());
        let child_stderr = stdio_from_fd(slave.as_raw_fd());
        let mut command = base_command(dir);
        command
            .args(args)
            .stdin(child_stdin)
            .stdout(child_stdout)
            .stderr(child_stderr);
        for (key, value) in extra_env {
            command.env(key, value);
        }
        unsafe {
            command.pre_exec(|| {
                // Detach from the test runner's controlling terminal. Raw mode
                // disables ISIG and reads 0x03 directly; signals and resize
                // target the child PID. Omitting TIOCSCTTY keeps the child from
                // becoming a session leader with a controlling tty, avoiding
                // macOS XNU vnode_revoke() invalidating the parent's retained
                // slave fd on child exit.
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().expect("spawn pty child");
        Self {
            master,
            slave,
            child,
            buffer: Vec::new(),
            position: 0,
            original_termios,
            label: format!("{PROG} {args:?}"),
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let mut offset = 0;
        while offset < bytes.len() {
            let written = unsafe {
                libc::write(
                    self.master.as_raw_fd(),
                    bytes[offset..].as_ptr().cast(),
                    bytes.len() - offset,
                )
            };
            if written < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                panic!("{}: terminal write failed: {error}", self.label);
            }
            if written == 0 {
                panic!("{}: terminal write made no progress", self.label);
            }
            offset += written as usize;
        }
    }

    fn send_str(&mut self, value: &str) {
        self.send(value.as_bytes());
    }

    fn pump(&mut self, wait_ms: i32) {
        let master = self.master.as_raw_fd();
        let mut poll_fd = libc::pollfd {
            fd: master,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut poll_fd, 1, wait_ms) };
        if ready <= 0 {
            return;
        }
        let mut chunk = [0u8; 4096];
        loop {
            let count = unsafe { libc::read(master, chunk.as_mut_ptr().cast(), chunk.len()) };
            if count <= 0 {
                break;
            }
            self.buffer.extend_from_slice(&chunk[..count as usize]);
            if (count as usize) < chunk.len() {
                break;
            }
            poll_fd.revents = 0;
            let more = unsafe { libc::poll(&mut poll_fd, 1, 0) };
            if more <= 0 {
                break;
            }
        }
    }

    fn expect(&mut self, needle: &[u8], timeout: Duration) -> Vec<u8> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(relative) = find_subslice(&self.buffer[self.position..], needle) {
                let end = self.position + relative + needle.len();
                let chunk = self.buffer[self.position..end].to_vec();
                self.position = end;
                return chunk;
            }
            if Instant::now() >= deadline {
                panic!(
                    "{}: timed out waiting for {:?}\n--- raw transcript ---\n{}",
                    self.label,
                    String::from_utf8_lossy(needle),
                    String::from_utf8_lossy(&self.buffer)
                );
            }
            self.pump(20);
        }
    }

    fn expect_prompt(&mut self) -> Vec<u8> {
        self.expect(PROMPT, Duration::from_secs(10))
    }

    fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                // Drain any output already buffered by the kernel.
                for _ in 0..5 {
                    self.pump(10);
                }
                return status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "{}: child did not exit in {timeout:?}\n--- raw transcript ---\n{}",
                    self.label,
                    String::from_utf8_lossy(&self.buffer)
                );
            }
            self.pump(20);
        }
    }

    fn assert_termios_restored(&self) {
        let after = snapshot_termios(self.slave.as_raw_fd(), "restored");
        if after != self.original_termios {
            panic!(
                "{}: terminal state not restored: before={:?} after={:?}",
                self.label, self.original_termios, after
            );
        }
    }

    fn transcript_text(&self) -> String {
        String::from_utf8_lossy(&self.buffer).into_owned()
    }

    fn contains(&self, needle: &str) -> bool {
        self.transcript_text().contains(needle)
    }

    fn resize(&mut self, columns: u16, rows: u16) {
        set_winsize(self.master.as_raw_fd(), columns, rows);
        let pid = self.child.id() as i32;
        let _ = unsafe { libc::kill(pid, libc::SIGWINCH) };
    }

    fn kill_signal(&self, signal: i32) {
        let pid = self.child.id() as i32;
        assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn pty_args() -> &'static [&'static str] {
    &["repl", "--no-config", "--no-history", "--no-color"]
}

#[test]
fn pty_bare_entry_and_clean_exit_restore_terminal() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(
        &dir,
        &[],
        &[("VAEL_REPL_HISTORY", ""), ("NO_COLOR", "1")],
        80,
    );
    session.expect_prompt();
    session.send_str("1 + 2\r");
    session.expect(b"\r\n3\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(".exit\r");
    let status = session.wait_exit(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    session.assert_termios_restored();
    let transcript = session.transcript_text();
    assert!(transcript.contains("\x1b[?2004h"), "{transcript}");
    assert!(transcript.contains("\x1b[?2004l"), "{transcript}");
    assert!(transcript.contains("\x1b[?25h"), "{transcript}");
}

#[test]
fn pty_multiline_editing_history_and_reverse_search() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();

    // Multi-line continuation.
    session.send_str("1 +\r");
    session.expect(CONT_PROMPT, Duration::from_secs(10));
    session.send_str("2\r");
    session.expect(b"\r\n3\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Home/End and grapheme motion.
    session.send_str("21 + 3");
    session.send(&[0x01, 0x06]); // Ctrl+A, Ctrl+F
    session.send_str("0");
    session.send(&[0x05]); // Ctrl+E
    session.send_str("\r");
    session.expect(b"\r\n204\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Kill word / yank and kill line / yank.
    session.send_str("1 + 99");
    session.send(&[0x17, 0x19]); // Ctrl+W, Ctrl+Y
    session.send_str("\r");
    session.expect(b"\r\n100\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str("7 + 8");
    session.send(&[0x01, 0x0b, 0x19]); // Ctrl+A, Ctrl+K, Ctrl+Y
    session.send_str("\r");
    session.expect(b"\r\n15\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Ctrl+Left word motion, then delete/backspace.
    session.send_str("12 + 34");
    session.send(b"\x1b[1;5D");
    session.send_str("1");
    session.send_str("\r");
    session.expect(b"\r\n146\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str("1 + 23");
    session.send(b"\x1b[D\x1b[D\x1b[3~");
    session.send_str("\r");
    session.expect(b"\r\n4\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // History Up/Down and reverse incremental search.
    session.send_str("40 + 2\r");
    session.expect(b"\r\n42\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send(b"\x1b[A"); // newest history: 40 + 2
    session.expect(b"> 40 + 2", Duration::from_secs(10));
    session.send_str("\r");
    session.expect(b"\r\n42\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send(&[0x12]); // Ctrl+R
    session.send_str("40");
    session.expect(b"(reverse-i-search)'40': ", Duration::from_secs(10));
    session.send_str("\r"); // accepts into editor only
    session.expect(b"> 40 + 2", Duration::from_secs(10));
    session.send_str("\r"); // deliberate submit
    session.expect(b"\r\n42\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str(".exit\r");
    let status = session.wait_exit(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    session.assert_termios_restored();
}

#[test]
fn pty_completion_paste_editor_commands_and_ctrl_c_d_ctrl_d() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();

    // Unique name completion.
    session.send_str("const helloWorld = 1\r");
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("helloW\t");
    session.expect(b"helloWorld", Duration::from_secs(10));
    session.send_str("\r");
    session.expect(b"\r\n1\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Getter-free property completion.
    session.send_str(
        "const obj = { get leaky() { globalThis.getterHits = (globalThis.getterHits || 0) + 1; return 7; } }\r",
    );
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("obj.le\t");
    session.expect(b"obj.leaky", Duration::from_secs(10));
    session.send(&[0x15]); // Ctrl+U clears line
    session.send(&[0x03]); // Ctrl+C
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("globalThis.getterHits ?? 0\r");
    session.expect(b"\r\n0\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Bracketed paste never executes a dot-command or submits until Enter.
    session.send(b"\x1b[200~.exit\n1 + 2\x1b[201~");
    session.expect(b"> 1 + 2", Duration::from_secs(10));
    session.send_str("\r");
    session.expect(b"REPL_SYNTAX", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("2 + 2\r");
    session.expect(b"\r\n4\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // .editor multiline submission with Ctrl+D, and .editor Ctrl+C discard.
    session.send_str(".editor\r");
    session.expect(EDITOR_PROMPT, Duration::from_secs(10));
    session.send_str("1 + 2\r");
    session.expect(b"[2] edit> ", Duration::from_secs(10));
    session.send_str("+ 3");
    session.send(&[0x04]); // Ctrl+D force submit
    session.expect(b"\r\n6\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str(".editor\r");
    session.expect(EDITOR_PROMPT, Duration::from_secs(10));
    session.send_str("4 + 4");
    session.send(&[0x03]);
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Ctrl+C while composing discards the buffer.
    session.send_str("9 + 9");
    session.send(&[0x03]);
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("2 + 2\r");
    session.expect(b"\r\n4\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // .clear resets bindings and .modules lists sorted specifiers.
    session.send_str("const clearMe = 1\r");
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(".clear\r");
    session.expect_prompt();
    session.send_str("clearMe\r");
    session.expect(b"clearMe is not defined", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(".modules\r");
    session.expect(b"vael:fs\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Ctrl+D on an empty primary prompt exits cleanly.
    session.send(&[0x04]);
    let status = session.wait_exit(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    session.assert_termios_restored();
}

#[test]
fn pty_completion_does_not_trigger_poisoned_array_setters() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();
    session.send_str(
        "void Object.defineProperty(Array.prototype, \"0\", { set(v) { globalThis.poisonHits++; }, configurable: true })\r",
    );
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("globalThis.poisonHits = 0\r");
    session.expect(b"\r\n0\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("const target = { alpha: 1 }\r");
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str(".he\t");
    session.expect(b".help", Duration::from_secs(10));
    session.send(&[0x03]);
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str("target.al\t");
    session.expect(b"target.alpha", Duration::from_secs(10));
    session.send(&[0x03]);
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str("conso\t");
    session.expect(b"console", Duration::from_secs(10));
    session.send(&[0x03]);
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();

    session.send_str("globalThis.poisonHits\r");
    session.expect(b"\r\n0\r\n", Duration::from_secs(10));
    session.expect_prompt();

    // Poisoned descriptor and split prototypes must stay inert for nested
    // property completion and implicit object display.
    session.send_str(
        "void Object.defineProperty(Object.prototype, \"get\", { get() { globalThis.poisonHits++; }, configurable: true })\r",
    );
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(
        "void Object.defineProperty(Object.prototype, \"set\", { get() { globalThis.poisonHits++; }, configurable: true })\r",
    );
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(
        "void (String.prototype[Symbol.split] = function () { globalThis.poisonHits++; return []; })\r",
    );
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("const nested = { child: { alpha: 1 } }\r");
    session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("nested.child.al\t");
    session.expect(b"nested.child.alpha", Duration::from_secs(10));
    session.send(&[0x03]);
    session.expect(b"^C\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("nested\r");
    session.expect(b"alpha", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("globalThis.poisonHits\r");
    session.expect(b"\r\n0\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(".exit\r");
    let status = session.wait_exit(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    session.assert_termios_restored();
}

#[test]
fn pty_interrupt_cpu_promise_timer_reset_and_external_signals() {
    if cfg!(feature = "node-compat") {
        // CPU loop.
        {
            let dir = isolated_dir();
            let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
            session.expect_prompt();
            session.send_str("const beforeInterrupt = 1\r");
            session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
            session.expect_prompt();
            session.send_str("console.log(\"READY_A\"); while (true) {}\r");
            session.expect(b"READY_A\r\n", Duration::from_secs(5));
            let start = Instant::now();
            session.send(&[0x03]);
            session.expect(
                b"Interrupted; session reset.\r\n",
                Duration::from_secs(5),
            );
            let latency = start.elapsed();
            session.expect_prompt();
            assert!(
                latency < Duration::from_secs(2),
                "CPU interrupt latency too high: {latency:?}"
            );
            session.send_str("6 * 7\r");
            session.expect(b"\r\n42\r\n", Duration::from_secs(10));
            session.expect_prompt();
            session.send_str("beforeInterrupt\r");
            session.expect(b"beforeInterrupt is not defined", Duration::from_secs(10));
            session.expect_prompt();
            session.send_str(".exit\r");
            let status = session.wait_exit(Duration::from_secs(10));
            assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
            session.assert_termios_restored();
        }

        // Pending promise.
        {
            let dir = isolated_dir();
            let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
            session.expect_prompt();
            session.send_str("console.log(\"READY_B\"); await new Promise(() => {})\r");
            session.expect(b"READY_B\r\n", Duration::from_secs(5));
            session.send(&[0x03]);
            session.expect(
                b"Interrupted; session reset.\r\n",
                Duration::from_secs(5),
            );
            session.expect_prompt();
            session.send_str("6 * 7\r");
            session.expect(b"\r\n42\r\n", Duration::from_secs(10));
            session.expect_prompt();
            session.send_str(".exit\r");
            let status = session.wait_exit(Duration::from_secs(10));
            assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
            session.assert_termios_restored();
        }

        // Long timer is cancelled with no late output.
        {
            let dir = isolated_dir();
            let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
            session.expect_prompt();
            session.send_str("import { setTimeout } from \"node:timers\"\r");
            session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
            session.expect_prompt();
            session.send_str(
                "setTimeout(() => console.log(\"LATE\" + \"_OUT\" + \"PUT\"), 120); console.log(\"READY_C\"); await new Promise(() => {})\r",
            );
            session.expect(b"READY_C\r\n", Duration::from_secs(5));
            session.send(&[0x03]);
            session.expect(
                b"Interrupted; session reset.\r\n",
                Duration::from_secs(5),
            );
            session.expect_prompt();
            session.send_str("import { setTimeout } from \"node:timers\"\r");
            session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
            session.expect_prompt();
            session.send_str("await new Promise(r => setTimeout(() => r(1), 250))\r");
            session.expect(b"\r\n1\r\n", Duration::from_secs(10));
            session.expect_prompt();
            assert!(
                !session.contains("LATE_OUTPUT\r\n"),
                "late timer output: {}",
                session.transcript_text()
            );
            session.send_str(".exit\r");
            let status = session.wait_exit(Duration::from_secs(10));
            assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
            session.assert_termios_restored();
        }
    }

    // Interrupt with Node compatibility disabled.
    {
        let dir = isolated_dir();
        let args = [
            "repl",
            "--no-config",
            "--no-history",
            "--no-color",
            "--no-node-compat",
        ];
        let mut session = PtySession::spawn(&dir, &args, &[], 80);
        session.expect_prompt();
        session.send_str("console.log(\"READY_D\"); while (true) {}\r");
        session.expect(b"READY_D\r\n", Duration::from_secs(5));
        session.send(&[0x03]);
        session.expect(
            b"Interrupted; session reset.\r\n",
            Duration::from_secs(5),
        );
        session.expect_prompt();
        session.send_str("6 * 7\r");
        session.expect(b"\r\n42\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str(".exit\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
        session.assert_termios_restored();
    }

    // External SIGINT and rapid repeated interrupt coalesce to one reset.
    {
        let dir = isolated_dir();
        let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
        session.expect_prompt();
        session.send_str("console.log(\"READY_E\"); while (true) {}\r");
        session.expect(b"READY_E\r\n", Duration::from_secs(5));
        session.kill_signal(libc::SIGINT);
        session.expect(
            b"Interrupted; session reset.\r\n",
            Duration::from_secs(5),
        );
        session.expect_prompt();
        session.send_str("console.log(\"READY_F\"); await new Promise(() => {})\r");
        session.expect(b"READY_F\r\n", Duration::from_secs(5));
        session.kill_signal(libc::SIGINT);
        session.kill_signal(libc::SIGINT);
        session.expect(
            b"Interrupted; session reset.\r\n",
            Duration::from_secs(5),
        );
        session.expect_prompt();
        let transcript = session.transcript_text();
        assert_eq!(
            transcript.matches("Interrupted; session reset.").count(),
            2,
            "{transcript}"
        );
        session.send_str("6 * 7\r");
        session.expect(b"\r\n42\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str(".exit\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
        session.assert_termios_restored();
    }

    // External SIGTERM requests cleanup and exit code 130.
    {
        let dir = isolated_dir();
        let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
        session.expect_prompt();
        session.kill_signal(libc::SIGTERM);
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(130), "{}", session.transcript_text());
        session.assert_termios_restored();
    }
}

#[test]
fn pty_persistent_history_across_launches_and_opt_out() {
    let dir = isolated_dir();
    let args = ["repl", "--no-config", "--no-color"];
    {
        let mut session = PtySession::spawn(&dir, &args, &[], 80);
        session.expect_prompt();
        session.send_str("40 + 2\r");
        session.expect(b"\r\n42\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str(".exit\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    }
    let history_path = dir.path().join("state").join("vaeljs").join("repl_history");
    let content = fs::read_to_string(&history_path).expect("history file");
    assert_eq!(content, "\"40 + 2\"\n");
    let mode = fs::metadata(&history_path)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    {
        let mut session = PtySession::spawn(&dir, &args, &[], 80);
        session.expect_prompt();
        session.send(b"\x1b[A");
        session.expect(b"> 40 + 2", Duration::from_secs(10));
        session.send_str("\r");
        session.expect(b"\r\n42\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str(".exit\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    }

    // --no-history never creates the default directory.
    {
        let dir = isolated_dir();
        let args = ["repl", "--no-config", "--no-history", "--no-color"];
        let mut session = PtySession::spawn(&dir, &args, &[], 80);
        session.expect_prompt();
        session.send_str("1 + 1\r");
        session.expect(b"\r\n2\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str(".exit\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
        assert!(!dir.path().join("state").join("vaeljs").exists());
    }

    // VAEL_REPL_HISTORY="" is a hard opt-out even with an explicit path.
    {
        let dir = isolated_dir();
        let args = [
            "repl",
            "--no-config",
            "--history-file",
            "explicit.hist",
            "--no-color",
        ];
        let mut session = PtySession::spawn(&dir, &args, &[("VAEL_REPL_HISTORY", "")], 80);
        session.expect_prompt();
        session.send_str("1 + 1\r");
        session.expect(b"\r\n2\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str(".exit\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
        assert!(!dir.path().join("explicit.hist").exists());
    }
}

#[test]
fn pty_resize_overflow_and_restore_after_error_and_exit() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();
    session.resize(20, 10);
    session.expect_prompt();
    session.send_str("0123456789012345678901234567890123456789ZZZEND");
    session.expect(b"<", Duration::from_secs(10));
    session.expect(b"ZZZEND", Duration::from_secs(10));
    session.send(&[0x15]); // Ctrl+U
    session.expect_prompt();
    session.send_str("2 + 2\r");
    session.expect(b"\r\n4\r\n", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("missingFunction()\r");
    session.expect(b"missingFunction is not defined", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str(".exit\r");
    let status = session.wait_exit(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{}", session.transcript_text());
    session.assert_termios_restored();

    if cfg!(feature = "node-compat") {
        let dir = isolated_dir();
        let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
        session.expect_prompt();
        session.send_str("import process from \"node:process\"\r");
        session.expect(b"\r\nundefined\r\n", Duration::from_secs(10));
        session.expect_prompt();
        session.send_str("process.exit(9)\r");
        let status = session.wait_exit(Duration::from_secs(10));
        assert_eq!(status.code(), Some(9), "{}", session.transcript_text());
        session.assert_termios_restored();
    }
}

#[test]
fn pty_tty_stdin_with_piped_stdout_uses_cooked_lines() {
    let dir = isolated_dir();
    let mut master: RawFd = -1;
    let mut slave: RawFd = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    assert!(master >= 0 && slave >= 0);
    mark_cloexec(master);
    mark_cloexec(slave);
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    let stdin_file = File::from(dup_cloexec(slave.as_raw_fd()));
    let mut command = base_command(&dir);
    command
        .args(pty_args())
        .stdin(Stdio::from(stdin_file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.spawn().expect("spawn cooked child");
    let mut writer = File::from(dup_cloexec(master.as_raw_fd()));
    writer
        .write_all(b"1 + 2\n.exit\n")
        .expect("write tty input");
    drop(writer);
    let output = child.wait_with_output().expect("wait cooked");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "3\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}
