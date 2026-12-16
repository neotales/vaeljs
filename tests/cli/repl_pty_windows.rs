// Windows ConPTY harness and real-binary REPL tests.
//
// Included by both CLI test crates with per-binary BIN and PROG.

use std::ffi::c_void;
use std::fs;
use std::io;
use std::ptr;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};

/// Strip VT escape sequences and control bytes from a raw ConPTY byte stream,
/// keeping printable UTF-8 text plus `\r`, `\n`, and `\t`.
///
/// Complete CSI, OSC, DCS/SOS/PM/APC, and two-byte ESC sequences are removed. A
/// trailing incomplete ESC sequence at the end of the buffer is held back so a
/// chunk split never leaks escape fragments as text. A CUF cursor-forward of
/// one cell (`ESC[C` or `ESC[1C`) becomes a single space because ConPTY emits
/// it instead of trailing spaces.
fn strip_vt(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == 0x1b {
            let Some(&kind) = bytes.get(i + 1) else {
                break;
            };
            match kind {
                b'[' => {
                    // CSI: parameter/intermediate bytes 0x20..=0x3f, final
                    // byte 0x40..=0x7e.
                    let mut j = i + 2;
                    let mut next = None;
                    let mut final_byte = None;
                    while j < bytes.len() {
                        let body = bytes[j];
                        if (0x40..=0x7e).contains(&body) {
                            next = Some(j + 1);
                            final_byte = Some(body);
                            break;
                        }
                        if !(0x20..=0x3f).contains(&body) {
                            next = Some(j);
                            break;
                        }
                        j += 1;
                    }
                    match next {
                        Some(end) => {
                            if final_byte == Some(b'C') {
                                let params = &bytes[i + 2..end - 1];
                                let single_step = params.is_empty()
                                    || std::str::from_utf8(params).ok().is_some_and(|text| {
                                        text.bytes().all(|b| b.is_ascii_digit())
                                            && text.parse::<u32>().ok() == Some(1)
                                    });
                                if single_step {
                                    out.push(' ');
                                }
                            }
                            i = end;
                        }
                        None => break,
                    }
                }
                b']' => {
                    // OSC: terminated by BEL or ST (ESC \).
                    let mut j = i + 2;
                    let mut next = None;
                    while j < bytes.len() {
                        if bytes[j] == 0x07 {
                            next = Some(j + 1);
                            break;
                        }
                        if bytes[j] == 0x1b {
                            if j + 1 >= bytes.len() {
                                break;
                            }
                            if bytes[j + 1] == b'\\' {
                                next = Some(j + 2);
                                break;
                            }
                        }
                        j += 1;
                    }
                    match next {
                        Some(end) => i = end,
                        None => break,
                    }
                }
                b'P' | b'X' | b'^' | b'_' => {
                    // DCS/SOS/PM/APC: terminated by ST (ESC \).
                    let mut j = i + 2;
                    let mut next = None;
                    while j + 1 < bytes.len() {
                        if bytes[j] == 0x1b && bytes[j + 1] == b'\\' {
                            next = Some(j + 2);
                            break;
                        }
                        j += 1;
                    }
                    match next {
                        Some(end) => i = end,
                        None => break,
                    }
                }
                _ => {
                    // Two-byte ESC sequence.
                    i += 2;
                }
            }
        } else if byte == b'\r' || byte == b'\n' || byte == b'\t' {
            out.push(byte as char);
            i += 1;
        } else if byte < 0x20 || byte == 0x7f {
            i += 1;
        } else if byte < 0x80 {
            out.push(byte as char);
            i += 1;
        } else {
            let width = match byte {
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => 0,
            };
            if width != 0 && i + width <= bytes.len() {
                if let Ok(text) = std::str::from_utf8(&bytes[i..i + width]) {
                    if let Some(ch) = text.chars().next() {
                        if !ch.is_control() {
                            out.push(ch);
                        }
                        i += width;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }
    out
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn quote_arg(value: &str) -> String {
    if !value.is_empty() && !value.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return value.to_string();
    }
    let mut out = String::from("\"");
    for ch in value.chars() {
        if ch == '"' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn isolated_dir() -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::create_dir_all(dir.path().join("home")).expect("home");
    dir
}

fn build_environment(dir: &TempDir, extra_env: &[(&str, &str)]) -> Vec<u16> {
    let mut values: Vec<(String, String)> = std::env::vars().collect();
    let overrides = [
        ("HOME".to_string(), dir.path().join("home").display().to_string()),
        (
            "XDG_STATE_HOME".to_string(),
            dir.path().join("state").display().to_string(),
        ),
        (
            "XDG_DATA_HOME".to_string(),
            dir.path().join("data").display().to_string(),
        ),
        (
            "XDG_CACHE_HOME".to_string(),
            dir.path().join("cache").display().to_string(),
        ),
        ("TERM".to_string(), "xterm".to_string()),
    ];
    let removed = [
        "VAELJS_ALLOW_REMOTE",
        "VAELJS_NODE_GLOBALS",
        "VAEL_REPL_HISTORY",
        "NO_COLOR",
        "FORCE_COLOR",
    ];
    values.retain(|(key, _)| {
        !removed
            .iter()
            .any(|name| key.eq_ignore_ascii_case(name))
            && !overrides
                .iter()
                .any(|(name, _)| key.eq_ignore_ascii_case(name))
    });
    for (key, value) in overrides {
        values.push((key, value));
    }
    for (key, value) in extra_env {
        values.push(((*key).to_string(), (*value).to_string()));
    }
    values.sort_by_key(|a| a.0.to_ascii_uppercase());
    let mut block = Vec::new();
    for (key, value) in values {
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

const MAX_CAPTURE_BYTES: usize = 4 * 1024 * 1024;

/// Sendable representation of a raw Windows handle token (not a pointer the
/// compiler accepts across threads directly).
#[derive(Clone, Copy)]
struct SendHandle(isize);

impl SendHandle {
    fn from_handle(handle: HANDLE) -> Self {
        Self(handle as isize)
    }

    fn handle(self) -> HANDLE {
        self.0 as HANDLE
    }
}

/// Scoped owner for an acquired Win32 handle.
struct OwnedHandle {
    handle: HANDLE,
}

impl OwnedHandle {
    fn new(handle: HANDLE) -> Self {
        Self { handle }
    }

    fn get(&self) -> HANDLE {
        self.handle
    }

    fn into_raw(mut self) -> HANDLE {
        let handle = self.handle;
        self.handle = ptr::null_mut();
        handle
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Scoped owner for a pseudoconsole.
struct OwnedPseudoConsole {
    hpc: HPCON,
}

impl OwnedPseudoConsole {
    fn new(hpc: HPCON) -> Self {
        Self { hpc }
    }

    fn get(&self) -> HPCON {
        self.hpc
    }
}

impl Drop for OwnedPseudoConsole {
    fn drop(&mut self) {
        if self.hpc != 0 {
            unsafe {
                ClosePseudoConsole(self.hpc);
            }
        }
    }
}

/// Scoped owner for an initialized process attribute list.
struct AttrList {
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
}

impl Drop for AttrList {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.ptr);
        }
    }
}

struct PtySession {
    hpc: Option<OwnedPseudoConsole>,
    input_write: Option<OwnedHandle>,
    process: OwnedHandle,
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    plain_position: usize,
    label: String,
}

impl PtySession {
    fn spawn(dir: &TempDir, args: &[&str], extra_env: &[(&str, &str)], columns: u16) -> Self {
        let (input_read, input_write) = {
            let mut read: HANDLE = ptr::null_mut();
            let mut write: HANDLE = ptr::null_mut();
            let created = unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) };
            if created == 0 {
                panic!("CreatePipe failed: {}", io::Error::last_os_error());
            }
            (OwnedHandle::new(read), OwnedHandle::new(write))
        };
        assert_ne!(
            unsafe {
                SetHandleInformation(input_write.get(), HANDLE_FLAG_INHERIT, 0)
            },
            0,
            "SetHandleInformation(input_write) failed: {}",
            io::Error::last_os_error()
        );
        let (output_read, output_write) = {
            let mut read: HANDLE = ptr::null_mut();
            let mut write: HANDLE = ptr::null_mut();
            let created = unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) };
            if created == 0 {
                panic!("CreatePipe failed: {}", io::Error::last_os_error());
            }
            (OwnedHandle::new(read), OwnedHandle::new(write))
        };
        assert_ne!(
            unsafe {
                SetHandleInformation(output_read.get(), HANDLE_FLAG_INHERIT, 0)
            },
            0,
            "SetHandleInformation(output_read) failed: {}",
            io::Error::last_os_error()
        );
        let mut hpc_raw: HPCON = 0;
        let size = COORD {
            X: columns as i16,
            Y: 30,
        };
        let hr = unsafe {
            CreatePseudoConsole(
                size,
                input_read.get(),
                output_write.get(),
                0,
                &mut hpc_raw,
            )
        };
        assert!(hr >= 0, "CreatePseudoConsole failed: {hr:#x}");
        let hpc = OwnedPseudoConsole::new(hpc_raw);
        drop(input_read);
        drop(output_write);

        let mut attr_size = 0usize;
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_size);
        }
        assert!(attr_size > 0, "attribute list size query failed");
        let words = attr_size.div_ceil(std::mem::size_of::<usize>());
        let mut attr_buffer = vec![0usize; words];
        let attr_ptr = attr_buffer.as_mut_ptr().cast::<c_void>();
        unsafe {
            assert_ne!(
                InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size),
                0,
                "InitializeProcThreadAttributeList failed: {}",
                io::Error::last_os_error()
            );
        }
        let attr_list = AttrList { ptr: attr_ptr };
        unsafe {
            let value = hpc.get() as *const c_void;
            assert_ne!(
                UpdateProcThreadAttribute(
                    attr_ptr,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    value,
                    std::mem::size_of::<HPCON>(),
                    ptr::null_mut(),
                    ptr::null(),
                ),
                0,
                "UpdateProcThreadAttribute failed: {}",
                io::Error::last_os_error()
            );
        }

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attr_ptr;
        // Requiring explicit std handles keeps CreateProcessW from inheriting
        // the parent's possibly pipe-redirected stdio (e.g. under nextest);
        // null handles bind the child to the pseudoconsole instead.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = ptr::null_mut();
        startup.StartupInfo.hStdOutput = ptr::null_mut();
        startup.StartupInfo.hStdError = ptr::null_mut();

        let exe_wide = wide(BIN);
        let mut command_line = quote_arg(BIN);
        for arg in args {
            command_line.push(' ');
            command_line.push_str(&quote_arg(arg));
        }
        let mut command_wide = wide(&command_line);
        let current_dir = wide(&dir.path().display().to_string());
        let environment = build_environment(dir, extra_env);
        let mut process_info = PROCESS_INFORMATION::default();
        let created = unsafe {
            CreateProcessW(
                exe_wide.as_ptr(),
                command_wide.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast::<c_void>(),
                current_dir.as_ptr(),
                &startup.StartupInfo,
                &mut process_info,
            )
        };
        let create_error = if created == 0 {
            Some(io::Error::last_os_error())
        } else {
            None
        };
        drop(attr_list);
        if let Some(error) = create_error {
            panic!("CreateProcessW failed: {error}");
        }
        let process = OwnedHandle::new(process_info.hProcess);
        let thread = OwnedHandle::new(process_info.hThread);
        drop(thread);

        let output = Arc::new(Mutex::new(Vec::new()));
        let thread_output = Arc::clone(&output);
        let output_read = SendHandle::from_handle(output_read.into_raw());
        let reader = thread::spawn(move || {
            let output_read = OwnedHandle::new(output_read.handle());
            let mut buffer = [0u8; 4096];
            loop {
                let mut count = 0u32;
                let ok = unsafe {
                    ReadFile(
                        output_read.get(),
                        buffer.as_mut_ptr(),
                        buffer.len() as u32,
                        &mut count,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || count == 0 {
                    break;
                }
                if let Ok(mut guard) = thread_output.lock() {
                    let remaining = MAX_CAPTURE_BYTES.saturating_sub(guard.len());
                    let take = remaining.min(count as usize);
                    guard.extend_from_slice(&buffer[..take]);
                }
            }
        });

        Self {
            hpc: Some(hpc),
            input_write: Some(input_write),
            process,
            output,
            reader: Some(reader),
            plain_position: 0,
            label: format!("{PROG} {args:?}"),
        }
    }

    fn transcript(&self) -> Vec<u8> {
        self.output.lock().map(|guard| guard.clone()).unwrap_or_default()
    }

    fn send(&mut self, bytes: &[u8]) {
        let mut offset = 0;
        while offset < bytes.len() {
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.input_write
                        .as_ref()
                        .expect("input pipe is open")
                        .get(),
                    bytes[offset..].as_ptr(),
                    (bytes.len() - offset) as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            assert_ne!(ok, 0, "{}: WriteFile failed", self.label);
            assert_ne!(written, 0, "{}: WriteFile made no progress", self.label);
            offset += written as usize;
        }
    }

    fn send_str(&mut self, value: &str) {
        self.send(value.as_bytes());
    }

    fn exit_status_now(&self) -> Option<i32> {
        if unsafe { WaitForSingleObject(self.process.get(), 0) } != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0u32;
        if unsafe { GetExitCodeProcess(self.process.get(), &mut code) } == 0 {
            return None;
        }
        Some(code as i32)
    }

    fn expect_plain(&mut self, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let transcript = self.transcript();
            let plain = strip_vt(&transcript);
            let start = self.plain_position.min(plain.len());
            if let Some(rest) = plain.get(start..) {
                if let Some(relative) = rest.find(needle) {
                    let end = start + relative + needle.len();
                    let chunk = rest[..relative + needle.len()].to_string();
                    self.plain_position = end;
                    return chunk;
                }
            }
            if Instant::now() >= deadline {
                let exit = match self.exit_status_now() {
                    Some(code) => format!("child_exit_code={code}"),
                    None => "child still running".to_string(),
                };
                panic!(
                    "{}: timed out waiting for {needle:?} ({exit})\n--- raw escaped transcript ---\n{}\n--- plain transcript ---\n{plain}",
                    self.label,
                    transcript.escape_ascii(),
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn expect_prompt(&mut self) -> String {
        self.expect_plain(">", Duration::from_secs(15))
    }

    fn wait_exit(&mut self, timeout: Duration) -> i32 {
        let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let wait = unsafe { WaitForSingleObject(self.process.get(), timeout_ms) };
        if wait == WAIT_TIMEOUT {
            let transcript = self.transcript();
            let exit = match self.exit_status_now() {
                Some(code) => format!("child_exit_code={code}"),
                None => "child still running".to_string(),
            };
            unsafe {
                TerminateProcess(self.process.get(), 1);
                WaitForSingleObject(self.process.get(), 5_000);
            }
            panic!(
                "{}: child did not exit ({exit})\n--- raw escaped transcript ---\n{}\n--- plain transcript ---\n{}",
                self.label,
                transcript.escape_ascii(),
                strip_vt(&transcript),
            );
        }
        assert_eq!(wait, WAIT_OBJECT_0);
        let mut code = 0u32;
        unsafe {
            assert_ne!(GetExitCodeProcess(self.process.get(), &mut code), 0);
        }
        code as i32
    }

    fn resize(&self, columns: u16, rows: u16) {
        let size = COORD {
            X: columns as i16,
            Y: rows as i16,
        };
        let hr = unsafe {
            ResizePseudoConsole(self.hpc.as_ref().expect("pseudoconsole is open").get(), size)
        };
        assert!(hr >= 0, "ResizePseudoConsole failed: {hr:#x}");
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if unsafe { WaitForSingleObject(self.process.get(), 0) } == WAIT_TIMEOUT {
            unsafe {
                TerminateProcess(self.process.get(), 1);
                WaitForSingleObject(self.process.get(), 5_000);
            }
        }
        // Tear down the pseudoconsole and input pipe before joining the output
        // reader: ClosePseudoConsole closes the ConPTY output pipe so the
        // blocking ReadFile observes EOF instead of deadlocking the join.
        let _ = self.hpc.take();
        let _ = self.input_write.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn pty_args() -> &'static [&'static str] {
    &["repl", "--no-config", "--no-history", "--no-color"]
}

#[test]
fn strip_vt_keeps_text_and_drops_escape_sequences() {
    assert_eq!(strip_vt(b"\x1b[2K> \r\x1b[2C"), "> \r");
    assert_eq!(
        strip_vt(
            b"\x1b[?9001h\x1b[?1004h\x1b[?2004h\x1b[?25l\x1b[2J\x1b[m\x1b[H\x1b]0;vjs.exe\x07\x1b[?25h>\x1b[K\x1b[1C"
        ),
        "> "
    );
    assert_eq!(
        strip_vt(b"Interrupted;\x1b[1Csession\x1b[1Creset."),
        "Interrupted; session reset."
    );
    assert_eq!(strip_vt(b"\x1b]0;title\x07ok\x1b]8;;url\x1b\\!"), "ok!");
    assert_eq!(strip_vt(b"a\x1bPq#0\x1b\\b"), "ab");
    assert_eq!(strip_vt(b"tail\x1b["), "tail");
    assert_eq!(strip_vt("héllo\t\n".as_bytes()), "héllo\t\n");
}

#[test]
fn conpty_bare_entry_multiline_editing_and_exit() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(
        &dir,
        &[],
        &[("VAEL_REPL_HISTORY", ""), ("NO_COLOR", "1")],
        80,
    );
    session.expect_prompt();
    session.send_str("100 + 23\r");
    session.expect_plain("123", Duration::from_secs(15));
    session.expect_prompt();
    session.send_str("40 +\r");
    session.expect_plain("...", Duration::from_secs(15));
    session.send_str("2\r");
    session.expect_plain("42", Duration::from_secs(15));
    session.expect_prompt();
    session.send_str(".exit\r");
    assert_eq!(session.wait_exit(Duration::from_secs(15)), 0);
}

#[test]
fn conpty_explicit_editing_history_paste_editor_and_resize() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();
    session.send_str("21 + 3");
    session.send(&[0x01, 0x06]);
    session.send_str("0");
    session.send(&[0x05, b'\r']);
    session.expect_plain("204", Duration::from_secs(15));
    session.expect_prompt();

    session.send_str("300 + 45\r");
    session.expect_plain("345", Duration::from_secs(15));
    session.expect_prompt();
    session.send(b"\x1b[A\r");
    session.expect_plain("345", Duration::from_secs(15));
    session.expect_prompt();

    session.send_str(".editor\r");
    session.expect_plain("edit>", Duration::from_secs(15));
    session.send_str("100 + 20\r");
    session.expect_plain("[2] edit>", Duration::from_secs(15));
    session.send_str("+ 5");
    session.send(&[0x04]);
    session.expect_plain("125", Duration::from_secs(15));
    session.expect_prompt();

    session.resize(20, 10);
    session.send_str("6 * 7\r");
    session.expect_plain("42", Duration::from_secs(15));
    session.expect_prompt();
    session.send_str(".exit\r");
    assert_eq!(session.wait_exit(Duration::from_secs(15)), 0);
}

#[test]
fn conpty_interrupt_resets_realm_and_restores_prompt() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();
    session.send_str("let before = 91\r");
    session.expect_plain("undefined", Duration::from_secs(15));
    session.expect_prompt();
    session.send_str("console.log(\"READY\" + \"_WIN\"); while (true) {}\r");
    session.expect_plain("READY_WIN", Duration::from_secs(15));
    session.send(&[0x03]);
    session.expect_plain(
        "Interrupted; session reset.",
        Duration::from_secs(15),
    );
    session.expect_prompt();
    session.send_str("typeof before\r");
    session.expect_plain("undefined", Duration::from_secs(15));
    session.expect_prompt();
    session.send_str("6 * 7\r");
    session.expect_plain("42", Duration::from_secs(15));
    session.expect_prompt();
    session.send_str(".exit\r");
    assert_eq!(session.wait_exit(Duration::from_secs(15)), 0);
}
