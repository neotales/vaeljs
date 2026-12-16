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
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};

const PROMPT: &[u8] = b"\x1b[2K> \r\x1b[2C";
const CONT_PROMPT: &[u8] = b"\x1b[2K... \r\x1b[4C";

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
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
    values.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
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

struct PtySession {
    hpc: HPCON,
    input_write: HANDLE,
    process: HANDLE,
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    position: usize,
    label: String,
}

impl PtySession {
    fn spawn(dir: &TempDir, args: &[&str], extra_env: &[(&str, &str)], columns: u16) -> Self {
        let mut input_read: HANDLE = ptr::null_mut();
        let mut input_write: HANDLE = ptr::null_mut();
        let mut output_read: HANDLE = ptr::null_mut();
        let mut output_write: HANDLE = ptr::null_mut();
        unsafe {
            assert_ne!(CreatePipe(&mut input_read, &mut input_write, ptr::null(), 0), 0);
            assert_ne!(
                CreatePipe(&mut output_read, &mut output_write, ptr::null(), 0),
                0
            );
            SetHandleInformation(input_write, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(output_read, HANDLE_FLAG_INHERIT, 0);
        }
        let mut hpc: HPCON = 0;
        let size = COORD {
            X: columns as i16,
            Y: 30,
        };
        let hr = unsafe { CreatePseudoConsole(size, input_read, output_write, 0, &mut hpc) };
        assert!(hr >= 0, "CreatePseudoConsole failed: {hr:#x}");
        unsafe {
            CloseHandle(input_read);
            CloseHandle(output_write);
        }

        let mut attr_size = 0usize;
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attr_size);
        }
        let mut attr_buffer = vec![0u8; attr_size];
        let attr_ptr = attr_buffer.as_mut_ptr().cast::<c_void>();
        unsafe {
            assert_ne!(
                InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size),
                0
            );
            let value = &hpc as *const HPCON as *const c_void;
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
                0
            );
        }

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attr_ptr;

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
        unsafe {
            DeleteProcThreadAttributeList(attr_ptr);
        }
        assert_ne!(
            created,
            0,
            "CreateProcessW failed: {}",
            io::Error::last_os_error()
        );
        unsafe {
            CloseHandle(process_info.hThread);
        }

        let output = Arc::new(Mutex::new(Vec::new()));
        let thread_output = Arc::clone(&output);
        let reader = thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                let mut count = 0u32;
                let ok = unsafe {
                    ReadFile(
                        output_read,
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
                    guard.extend_from_slice(&buffer[..count as usize]);
                }
            }
            unsafe {
                CloseHandle(output_read);
            }
        });

        Self {
            hpc,
            input_write,
            process: process_info.hProcess,
            output,
            reader: Some(reader),
            position: 0,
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
                    self.input_write,
                    bytes[offset..].as_ptr(),
                    (bytes.len() - offset) as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            assert_ne!(ok, 0, "{}: WriteFile failed", self.label);
            offset += written as usize;
        }
    }

    fn send_str(&mut self, value: &str) {
        self.send(value.as_bytes());
    }

    fn expect(&mut self, needle: &[u8], timeout: Duration) -> Vec<u8> {
        let deadline = Instant::now() + timeout;
        loop {
            let transcript = self.transcript();
            if let Some(relative) = find_subslice(&transcript[self.position..], needle) {
                let end = self.position + relative + needle.len();
                let chunk = transcript[self.position..end].to_vec();
                self.position = end;
                return chunk;
            }
            if Instant::now() >= deadline {
                panic!(
                    "{}: timed out waiting for {:?}\n{}",
                    self.label,
                    String::from_utf8_lossy(needle),
                    String::from_utf8_lossy(&transcript)
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn expect_prompt(&mut self) -> Vec<u8> {
        self.expect(PROMPT, Duration::from_secs(15))
    }

    fn wait_exit(&mut self, timeout: Duration) -> i32 {
        let wait = unsafe { WaitForSingleObject(self.process, timeout.as_millis() as u32) };
        if wait == WAIT_TIMEOUT {
            unsafe {
                TerminateProcess(self.process, 1);
                WaitForSingleObject(self.process, 5_000);
            }
            panic!(
                "{}: child did not exit\n{}",
                self.label,
                String::from_utf8_lossy(&self.transcript())
            );
        }
        assert_eq!(wait, WAIT_OBJECT_0);
        let mut code = 0u32;
        unsafe {
            assert_ne!(GetExitCodeProcess(self.process, &mut code), 0);
        }
        code as i32
    }

    fn resize(&self, columns: u16, rows: u16) {
        let size = COORD {
            X: columns as i16,
            Y: rows as i16,
        };
        let hr = unsafe { ResizePseudoConsole(self.hpc, size) };
        assert!(hr >= 0, "ResizePseudoConsole failed: {hr:#x}");
    }

    fn transcript_text(&self) -> String {
        String::from_utf8_lossy(&self.transcript()).into_owned()
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if unsafe { WaitForSingleObject(self.process, 0) } == WAIT_TIMEOUT {
            unsafe {
                TerminateProcess(self.process, 1);
                WaitForSingleObject(self.process, 5_000);
            }
        }
        unsafe {
            ClosePseudoConsole(self.hpc);
            CloseHandle(self.input_write);
            if self.process != INVALID_HANDLE_VALUE && !self.process.is_null() {
                CloseHandle(self.process);
            }
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn pty_args() -> &'static [&'static str] {
    &["repl", "--no-config", "--no-history", "--no-color"]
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
    session.send_str("1 + 2\r");
    session.expect_prompt();
    assert!(session.transcript_text().contains("3"));
    session.send_str("1 +\r");
    session.expect(CONT_PROMPT, Duration::from_secs(15));
    session.send_str("2\r");
    session.expect_prompt();
    session.send_str(".exit\r");
    assert_eq!(session.wait_exit(Duration::from_secs(15)), 0);
    let transcript = session.transcript_text();
    assert!(transcript.contains("\x1b[?2004h"), "{transcript}");
    assert!(transcript.contains("\x1b[?2004l"), "{transcript}");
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
    session.expect_prompt();
    assert!(session.transcript_text().contains("204"));

    session.send_str("40 + 2\r");
    session.expect_prompt();
    session.send(b"\x1b[A\r");
    session.expect_prompt();
    session.send(b"\x1b[200~.exit\n1 + 2\x1b[201~");
    session.send_str("\r");
    session.expect_prompt();
    session.send_str("2 + 2\r");
    session.expect_prompt();
    session.send_str(".editor\r");
    session.expect(b"\x1b[2Kedit> \r\x1b[6C", Duration::from_secs(15));
    session.send_str("1 + 2\r+ 3");
    session.send(&[0x04]);
    session.expect_prompt();
    session.send_str("6 * 7\r");
    session.expect_prompt();
    session.resize(20, 10);
    session.send_str("1 + 1\r");
    session.expect_prompt();
    session.send_str(".exit\r");
    assert_eq!(session.wait_exit(Duration::from_secs(15)), 0);
}

#[test]
fn conpty_interrupt_resets_realm_and_restores_prompt() {
    let dir = isolated_dir();
    let mut session = PtySession::spawn(&dir, pty_args(), &[], 80);
    session.expect_prompt();
    session.send_str("let before = 1\r");
    session.expect_prompt();
    session.send_str("console.log(\"READY\"); while (true) {}\r");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if session.transcript_text().contains("READY") {
            break;
        }
        assert!(Instant::now() < deadline, "{}", session.transcript_text());
        thread::sleep(Duration::from_millis(10));
    }
    session.send(&[0x03]);
    session.expect(b"Interrupted; session reset.", Duration::from_secs(10));
    session.expect_prompt();
    session.send_str("6 * 7\r");
    session.expect_prompt();
    assert!(session.transcript_text().contains("42"));
    session.send_str(".exit\r");
    assert_eq!(session.wait_exit(Duration::from_secs(15)), 0);
}
