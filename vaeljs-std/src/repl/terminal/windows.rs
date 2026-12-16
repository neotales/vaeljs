//! Windows console raw-mode adapter using `ReadConsoleInputW` and VT output.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS,
    ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    ENABLE_WINDOW_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD,
    KEY_EVENT, KEY_EVENT_RECORD, LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, RIGHT_ALT_PRESSED,
    RIGHT_CTRL_PRESSED, ReadConsoleInputW, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleMode,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB,
    VK_UP,
};

/// Outcome of one bounded console input read.
#[derive(Debug)]
pub(crate) enum ReadOutcome {
    Bytes(usize),
    Timeout,
    Eof,
}

/// RAII Windows console mode guard.
pub(crate) struct TerminalGuard {
    active: bool,
    input: HANDLE,
    output: HANDLE,
    original_input: CONSOLE_MODE,
    original_output: CONSOLE_MODE,
    ui_is_stderr: bool,
    bracketed_paste: bool,
    style_used: bool,
}

impl TerminalGuard {
    /// Snapshots both console modes, enables VT output and record input, and
    /// writes the bracketed-paste enable sequence.
    pub(crate) fn enter(ui_is_stderr: bool) -> io::Result<Self> {
        let input = std_handle(STD_INPUT_HANDLE)?;
        let output = std_handle(if ui_is_stderr {
            STD_ERROR_HANDLE
        } else {
            STD_OUTPUT_HANDLE
        })?;
        let mut original_input: CONSOLE_MODE = 0;
        let mut original_output: CONSOLE_MODE = 0;
        // SAFETY: both handles are borrowed console handles and the output
        // pointers are valid stack locals.
        #[allow(unsafe_code)]
        let input_ok = unsafe { GetConsoleMode(input, &mut original_input) };
        if input_ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: as above for the chosen output handle.
        #[allow(unsafe_code)]
        let output_ok = unsafe { GetConsoleMode(output, &mut original_output) };
        if output_ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let new_output =
            original_output | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        let new_input = (original_input
            & !(ENABLE_ECHO_INPUT
                | ENABLE_LINE_INPUT
                | ENABLE_QUICK_EDIT_MODE
                | ENABLE_MOUSE_INPUT
                | ENABLE_PROCESSED_INPUT
                | ENABLE_VIRTUAL_TERMINAL_INPUT))
            | ENABLE_EXTENDED_FLAGS
            | ENABLE_WINDOW_INPUT;
        // SAFETY: output is a valid borrowed console handle.
        #[allow(unsafe_code)]
        if unsafe { SetConsoleMode(output, new_output) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: input is a valid borrowed console handle.
        #[allow(unsafe_code)]
        if unsafe { SetConsoleMode(input, new_input) } == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: restore output mode on partial initialization failure.
            #[allow(unsafe_code)]
            unsafe {
                SetConsoleMode(output, original_output);
            }
            return Err(error);
        }
        let mut guard = Self {
            active: true,
            input,
            output,
            original_input,
            original_output,
            ui_is_stderr,
            bracketed_paste: false,
            style_used: false,
        };
        if let Err(error) = write_ui(guard.ui_is_stderr, b"\x1b[?2004h") {
            let _ = guard.finish();
            return Err(error);
        }
        guard.bracketed_paste = true;
        Ok(guard)
    }

    /// Marks whether styling was emitted so cleanup can reset SGR.
    pub(crate) fn set_style_used(&mut self, used: bool) {
        self.style_used = used;
    }

    /// Restores bracketed paste, cursor visibility, SGR if used, and both modes.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let mut first_error = None;
        // Restore input first so a blocked output write cannot leave the
        // console in raw record mode.
        // SAFETY: input is a borrowed console handle captured at enter.
        #[allow(unsafe_code)]
        let input_restored = unsafe { SetConsoleMode(self.input, self.original_input) };
        if input_restored == 0 {
            first_error.get_or_insert_with(io::Error::last_os_error);
        }
        if self.bracketed_paste {
            self.bracketed_paste = false;
            if let Err(error) = write_ui(self.ui_is_stderr, b"\x1b[?2004l") {
                first_error.get_or_insert(error);
            }
        }
        if let Err(error) = write_ui(self.ui_is_stderr, b"\r\x1b[2K\x1b[?25h") {
            first_error.get_or_insert(error);
        }
        if self.style_used
            && let Err(error) = write_ui(self.ui_is_stderr, b"\x1b[0m")
        {
            first_error.get_or_insert(error);
        }
        // SAFETY: both handles are borrowed console handles captured at enter.
        #[allow(unused_unsafe)]
        #[allow(unsafe_code)]
        let output_restored = unsafe { SetConsoleMode(self.output, self.original_output) };
        if output_restored == 0 {
            first_error.get_or_insert_with(io::Error::last_os_error);
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = self.finish();
        }
    }
}

fn std_handle(kind: u32) -> io::Result<HANDLE> {
    // SAFETY: GetStdHandle takes a standard handle identifier and returns a
    // borrowed process handle (null or INVALID_HANDLE_VALUE on failure).
    #[allow(unsafe_code)]
    let handle = unsafe { GetStdHandle(kind) };
    if handle.is_null() || handle == (-1isize as HANDLE) {
        return Err(io::Error::last_os_error());
    }
    Ok(handle)
}

fn write_ui(ui_is_stderr: bool, bytes: &[u8]) -> io::Result<()> {
    if ui_is_stderr {
        let mut stderr = io::stderr();
        stderr.write_all(bytes)?;
        stderr.flush()
    } else {
        let mut stdout = io::stdout();
        stdout.write_all(bytes)?;
        stdout.flush()
    }
}

/// Queries the visible console window width in columns.
pub(crate) fn terminal_size(ui_is_stderr: bool) -> (usize, usize) {
    let Ok(output) = std_handle(if ui_is_stderr {
        STD_ERROR_HANDLE
    } else {
        STD_OUTPUT_HANDLE
    }) else {
        return (80, 24);
    };
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = {
        // SAFETY: all-zero is valid storage for the output parameter.
        #[allow(unsafe_code)]
        unsafe {
            std::mem::zeroed()
        }
    };
    // SAFETY: output is a borrowed console handle; info is a valid writable
    // output parameter.
    #[allow(unsafe_code)]
    let result = unsafe { GetConsoleScreenBufferInfo(output, &mut info) };
    if result == 0 {
        return (80, 24);
    }
    let columns = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    let rows = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
    if columns > 0 && rows > 0 {
        (columns as usize, rows as usize)
    } else {
        (80, 24)
    }
}

/// Per-reader Windows console input state retaining unprocessed records and
/// encoded remainders between bounded reads.
pub(crate) struct InputReader {
    pending_records: std::collections::VecDeque<INPUT_RECORD>,
    pending_bytes: std::collections::VecDeque<u8>,
    pending_high_surrogate: Option<u16>,
}

impl InputReader {
    /// Creates an empty reader with no carried-over console state.
    pub(crate) fn new() -> Self {
        Self {
            pending_records: std::collections::VecDeque::new(),
            pending_bytes: std::collections::VecDeque::new(),
            pending_high_surrogate: None,
        }
    }

    /// Reads console input records with a bounded wait and converts them into the
    /// common VT byte stream without dropping unprocessed records or encoded tails.
    pub(crate) fn read_input_timeout(
        &mut self,
        buf: &mut [u8],
        timeout_ms: u32,
        stop: &AtomicBool,
    ) -> io::Result<ReadOutcome> {
        if buf.is_empty() {
            return Ok(ReadOutcome::Timeout);
        }
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms));
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(ReadOutcome::Eof);
            }
            let mut out = Vec::with_capacity(buf.len());
            self.fill_output(buf, &mut out);
            if !out.is_empty() {
                let matched = out.len().min(buf.len());
                buf[..matched].copy_from_slice(&out[..matched]);
                return Ok(ReadOutcome::Bytes(matched));
            }
            if timeout_ms == 0 {
                return Ok(ReadOutcome::Timeout);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(ReadOutcome::Timeout);
            }
            let handle = std_handle(STD_INPUT_HANDLE)?;
            let wait_ms = remaining.as_millis().clamp(1, 50) as u32;
            // SAFETY: handle is a borrowed console input handle; wait_ms is bounded.
            #[allow(unsafe_code)]
            let wait = unsafe { WaitForSingleObject(handle, wait_ms) };
            if wait == WAIT_TIMEOUT {
                if std::time::Instant::now() >= deadline {
                    return Ok(ReadOutcome::Timeout);
                }
                continue;
            }
            if wait != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            let mut records = [INPUT_RECORD::default(); 16];
            let mut count = 0u32;
            // SAFETY: records has 16 initialized entries and count is writable.
            #[allow(unsafe_code)]
            let read = unsafe {
                ReadConsoleInputW(
                    handle,
                    records.as_mut_ptr(),
                    records.len() as u32,
                    &mut count,
                )
            };
            if read == 0 {
                return Err(io::Error::last_os_error());
            }
            self.pending_records
                .extend(records.iter().copied().take(count as usize));
        }
    }

    fn fill_output(&mut self, buf: &[u8], out: &mut Vec<u8>) {
        while out.len() < buf.len() {
            if self.pending_bytes.is_empty() {
                let Some(record) = self.pending_records.pop_front() else {
                    break;
                };
                if record.EventType != KEY_EVENT as u16 {
                    continue;
                }
                // SAFETY: EventType identifies the active union variant.
                #[allow(unsafe_code)]
                let key = unsafe { record.Event.KeyEvent };
                let mut encoded = Vec::with_capacity(16);
                self.append_key_record(key, &mut encoded);
                if encoded.is_empty() {
                    continue;
                }
                self.pending_bytes.extend(encoded);
            }
            let available = buf.len() - out.len();
            let take = self.pending_bytes.len().min(available);
            for _ in 0..take {
                if let Some(byte) = self.pending_bytes.pop_front() {
                    out.push(byte);
                }
            }
            if out.len() == buf.len() {
                break;
            }
        }
    }

    fn append_key_record(&mut self, key: KEY_EVENT_RECORD, out: &mut Vec<u8>) {
        if key.bKeyDown == 0 {
            return;
        }
        let repeat = key.wRepeatCount.clamp(1, 32);
        let mods = key.dwControlKeyState;
        let ctrl_mod = mods & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
        let alt = mods & LEFT_ALT_PRESSED != 0;
        let altgr = ctrl_mod && (mods & RIGHT_ALT_PRESSED != 0);
        let ctrl = ctrl_mod && !altgr;
        let vk = key.wVirtualKeyCode;
        // SAFETY: the union's UnicodeChar variant is the documented text input
        // field for KEY_EVENT_RECORD.
        #[allow(unsafe_code)]
        let code = unsafe { key.uChar.UnicodeChar };

        if alt && !ctrl {
            match vk {
                66 => out.extend_from_slice(b"\x1bb"),
                70 => out.extend_from_slice(b"\x1bf"),
                _ => {}
            }
            return;
        }

        if ctrl {
            let control = match vk {
                65 => Some(0x01), // A
                66 => Some(0x02), // B
                67 => Some(0x03), // C
                68 => Some(0x04), // D
                69 => Some(0x05), // E
                70 => Some(0x06), // F
                75 => Some(0x0b), // K
                76 => Some(0x0c), // L
                82 => Some(0x12), // R
                85 => Some(0x15), // U
                87 => Some(0x17), // W
                89 => Some(0x19), // Y
                37 => {
                    out.extend_from_slice(b"\x1b[1;5D");
                    return;
                }
                39 => {
                    out.extend_from_slice(b"\x1b[1;5C");
                    return;
                }
                VK_BACK => Some(0x08),
                _ => {
                    if code == 3 {
                        Some(0x03)
                    } else if code != 0 && code < 0x20 {
                        Some(code as u8)
                    } else {
                        None
                    }
                }
            };
            if let Some(byte) = control {
                for _ in 0..repeat {
                    out.push(byte);
                }
            }
            return;
        }

        let navigation = match vk {
            VK_UP => Some(&b"\x1b[A"[..]),
            VK_DOWN => Some(&b"\x1b[B"[..]),
            VK_RIGHT => Some(&b"\x1b[C"[..]),
            VK_LEFT => Some(&b"\x1b[D"[..]),
            VK_HOME => Some(&b"\x1b[H"[..]),
            VK_END => Some(&b"\x1b[F"[..]),
            VK_DELETE => Some(&b"\x1b[3~"[..]),
            VK_BACK => Some(&[0x08][..]),
            VK_RETURN => Some(&b"\r"[..]),
            VK_TAB => Some(&b"\t"[..]),
            VK_ESCAPE => Some(&[0x1b][..]),
            _ => None,
        };
        if let Some(sequence) = navigation {
            for _ in 0..repeat {
                out.extend_from_slice(sequence);
            }
            return;
        }

        if code == 0 {
            return;
        }
        let scalar = if (0xd800..=0xdbff).contains(&code) {
            self.pending_high_surrogate = Some(code);
            return;
        } else if (0xdc00..=0xdfff).contains(&code) {
            match self.pending_high_surrogate.take() {
                Some(high) => {
                    let code_point =
                        0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(code) - 0xdc00);
                    char::from_u32(code_point).unwrap_or('\u{fffd}')
                }
                None => '\u{fffd}',
            }
        } else {
            if self.pending_high_surrogate.take().is_some() {
                push_char(out, '\u{fffd}');
            }
            char::from_u32(u32::from(code)).unwrap_or('\u{fffd}')
        };
        for _ in 0..repeat {
            push_char(out, scalar);
        }
    }
}

fn push_char(out: &mut Vec<u8>, ch: char) {
    let mut buf = [0u8; 4];
    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use windows_sys::Win32::System::Console::{INPUT_RECORD_0, KEY_EVENT_RECORD_0};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_UP;

    fn key_record(vk: u16, code: u16, repeat: u16) -> INPUT_RECORD {
        INPUT_RECORD {
            EventType: KEY_EVENT as u16,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: 1,
                    wRepeatCount: repeat,
                    wVirtualKeyCode: vk,
                    wVirtualScanCode: 0,
                    uChar: KEY_EVENT_RECORD_0 { UnicodeChar: code },
                    dwControlKeyState: 0,
                },
            },
        }
    }

    #[test]
    fn reader_retains_repeat_bursts_and_surrogates_across_bounded_reads() {
        let stop = AtomicBool::new(false);
        let mut reader = InputReader::new();
        for _ in 0..3 {
            reader.pending_records.push_back(key_record(VK_UP, 0, 32));
        }
        let mut collected = Vec::new();
        let mut buf = [0u8; 128];
        for _ in 0..6 {
            match reader.read_input_timeout(&mut buf, 0, &stop).expect("read") {
                ReadOutcome::Bytes(count) => collected.extend_from_slice(&buf[..count]),
                _ => break,
            }
        }
        let mut expected = Vec::new();
        for _ in 0..96 {
            expected.extend_from_slice(b"\x1b[A");
        }
        assert_eq!(collected, expected);

        let mut surrogates = InputReader::new();
        surrogates
            .pending_records
            .push_back(key_record(0, 0xd83d, 1));
        assert!(matches!(
            surrogates
                .read_input_timeout(&mut buf, 0, &stop)
                .expect("read"),
            ReadOutcome::Timeout
        ));
        surrogates
            .pending_records
            .push_back(key_record(0, 0xde00, 1));
        let count = match surrogates
            .read_input_timeout(&mut buf, 0, &stop)
            .expect("read")
        {
            ReadOutcome::Bytes(count) => count,
            other => panic!("expected bytes, got {other:?}"),
        };
        assert_eq!(&buf[..count], "😀".as_bytes());
    }
}
