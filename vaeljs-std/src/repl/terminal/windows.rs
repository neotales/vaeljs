//! Windows console raw-mode adapter using `ReadConsoleInputW` and VT output.

use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS,
    ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    ENABLE_WINDOW_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD,
    KEY_EVENT, KEY_EVENT_RECORD, ReadConsoleInputW, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, RIGHT_ALT_PRESSED, RIGHT_CTRL_PRESSED, VK_BACK, VK_DELETE,
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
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
            // SAFETY: restore output mode on partial initialization failure.
            #[allow(unsafe_code)]
            unsafe {
                SetConsoleMode(output, original_output);
            }
            return Err(io::Error::last_os_error());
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
        #[allow(unsafe_code)]
        let output_restored = unsafe { SetConsoleMode(self.output, self.original_output) };
        if output_restored == 0 {
            first_error.get_or_insert_with(io::Error::last_os_error);
        }
        // SAFETY: input is a borrowed console handle captured at enter.
        #[allow(unsafe_code)]
        let input_restored = unsafe { SetConsoleMode(self.input, self.original_input) };
        if input_restored == 0 {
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

static PENDING_SURROGATE: Mutex<Option<u16>> = Mutex::new(None);

/// Reads console input records with a bounded wait and converts them into the
/// common VT byte stream.
pub(crate) fn read_input_timeout(
    buf: &mut [u8],
    timeout_ms: u32,
    stop: &AtomicBool,
) -> io::Result<ReadOutcome> {
    if buf.is_empty() {
        return Ok(ReadOutcome::Timeout);
    }
    let handle = std_handle(STD_INPUT_HANDLE)?;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms));
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(ReadOutcome::Eof);
        }
        let remaining = if timeout_ms == 0 {
            std::time::Duration::from_millis(0)
        } else {
            deadline.saturating_duration_since(std::time::Instant::now())
        };
        if timeout_ms > 0 && remaining.is_zero() {
            return Ok(ReadOutcome::Timeout);
        }
        let wait_ms = if timeout_ms == 0 {
            0
        } else {
            remaining.as_millis().clamp(1, 50) as u32
        };
        // SAFETY: handle is a borrowed console input handle; wait_ms is bounded.
        #[allow(unsafe_code)]
        let wait = unsafe { WaitForSingleObject(handle, wait_ms) };
        if wait == WAIT_TIMEOUT {
            if timeout_ms == 0 || std::time::Instant::now() >= deadline {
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
        let mut out = Vec::with_capacity(64);
        for record in records.iter().take(count as usize) {
            if record.EventType != KEY_EVENT as u16 {
                continue;
            }
            // SAFETY: EventType identifies the active union variant.
            #[allow(unsafe_code)]
            let key = unsafe { record.Event.KeyEvent };
            append_key_record(key, &mut out);
            if out.len() >= buf.len() {
                break;
            }
        }
        if !out.is_empty() {
            let take = out.len().min(buf.len());
            buf[..take].copy_from_slice(&out[..take]);
            return Ok(ReadOutcome::Bytes(take));
        }
    }
}

fn append_key_record(key: KEY_EVENT_RECORD, out: &mut Vec<u8>) {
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
        VK_RETURN => Some(&[b'\r'][..]),
        VK_TAB => Some(&[b'\t'][..]),
        VK_ESCAPE => Some(&[0x1b][..]),
        _ => None,
    };
    if let Some(sequence) = navigation {
        for _ in 0..repeat {
            out.extend_from_slice(sequence);
            if out.len() >= 128 {
                break;
            }
        }
        return;
    }

    if code == 0 {
        return;
    }
    let mut pending = PENDING_SURROGATE
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let scalar = if (0xd800..=0xdbff).contains(&code) {
        *pending = Some(code);
        return;
    } else if (0xdc00..=0xdfff).contains(&code) {
        match pending.take() {
            Some(high) => {
                let code_point =
                    0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(code) - 0xdc00);
                char::from_u32(code_point).unwrap_or('\u{fffd}')
            }
            None => '\u{fffd}',
        }
    } else {
        if pending.take().is_some() {
            push_char(out, '\u{fffd}');
        }
        char::from_u32(u32::from(code)).unwrap_or('\u{fffd}')
    };
    for _ in 0..repeat {
        push_char(out, scalar);
        if out.len() >= 128 {
            break;
        }
    }
}

fn push_char(out: &mut Vec<u8>, ch: char) {
    let mut buf = [0u8; 4];
    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
}
