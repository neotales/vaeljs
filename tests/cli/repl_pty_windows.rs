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
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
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
    position: usize,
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
        let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let wait = unsafe { WaitForSingleObject(self.process.get(), timeout_ms) };
        if wait == WAIT_TIMEOUT {
            unsafe {
                TerminateProcess(self.process.get(), 1);
                WaitForSingleObject(self.process.get(), 5_000);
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

    fn transcript_text(&self) -> String {
        String::from_utf8_lossy(&self.transcript()).into_owned()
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
