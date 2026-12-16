//! Incremental VT input decoder for the interactive shell.
//!
//! The decoder is a byte-at-a-time state machine so arbitrary read splits,
//! partial UTF-8 scalars, and bracketed-paste fences behave identically across
//! ranges. It never inserts a partial escape sequence.

/// Maximum UTF-8 bytes accepted for one line-editor buffer or paste.
pub(crate) const MAX_EDIT_BYTES: usize = 256 * 1024;

/// Maximum bytes accepted in one escape sequence, including the introducer.
const MAX_SEQUENCE_BYTES: usize = 32;

/// Maximum bytes retained for one bracketed paste before overflow discard.
const MAX_PASTE_BYTES: usize = MAX_EDIT_BYTES;

const PASTE_END: &[u8] = b"\x1b[201~";

/// A logical editing key produced by the input decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    /// A printable Unicode scalar.
    Char(char),
    /// Enter / Return (CR and CRLF collapse to one).
    Enter,
    /// Tab.
    Tab,
    /// Backspace or DEL.
    Backspace,
    /// Forward delete (`CSI 3~`).
    Delete,
    /// Escape, including a resolved bare escape.
    Escape,
    /// Up arrow.
    Up,
    /// Down arrow.
    Down,
    /// Left arrow.
    Left,
    /// Right arrow.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Ctrl+A.
    CtrlA,
    /// Ctrl+B.
    CtrlB,
    /// Ctrl+C.
    CtrlC,
    /// Ctrl+D.
    CtrlD,
    /// Ctrl+E.
    CtrlE,
    /// Ctrl+F.
    CtrlF,
    /// Ctrl+K.
    CtrlK,
    /// Ctrl+L.
    CtrlL,
    /// Ctrl+R.
    CtrlR,
    /// Ctrl+U.
    CtrlU,
    /// Ctrl+W.
    CtrlW,
    /// Ctrl+Y.
    CtrlY,
    /// Ctrl+Left.
    CtrlLeft,
    /// Ctrl+Right.
    CtrlRight,
    /// Alt+B (previous word).
    AltB,
    /// Alt+F (next word).
    AltF,
}

/// One decoded input event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InputEvent {
    /// A normal editing key.
    Key(Key),
    /// A complete bracketed-paste payload.
    Paste {
        /// Normalized pasted text.
        text: String,
        /// True when the payload exceeded the bound and was discarded.
        overflow: bool,
    },
    /// A paste interrupted by EOF or cancellation; the payload is discarded.
    PasteAborted,
    /// Malformed or truncated encoded text; emit at most one notice.
    Malformed,
}

#[derive(Clone, Debug)]
enum DecoderState {
    Ground,
    Utf8 {
        buf: [u8; 4],
        len: usize,
        expected: usize,
    },
    Esc,
    Csi {
        buf: Vec<u8>,
        total: usize,
        too_long: bool,
    },
    Ss3,
    Paste {
        data: Vec<u8>,
        overflow: bool,
        match_len: usize,
    },
}

/// Incremental VT input decoder.
#[derive(Clone, Debug)]
pub(crate) struct KeyDecoder {
    state: DecoderState,
    swallow_lf: bool,
}

impl Default for KeyDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyDecoder {
    /// Creates a decoder in the ground state.
    pub(crate) fn new() -> Self {
        Self {
            state: DecoderState::Ground,
            swallow_lf: false,
        }
    }

    /// Decodes a chunk of bytes, preserving state across calls.
    pub(crate) fn feed(&mut self, bytes: &[u8], out: &mut Vec<InputEvent>) {
        for &byte in bytes {
            self.feed_byte(byte, out);
        }
    }

    fn feed_byte(&mut self, byte: u8, out: &mut Vec<InputEvent>) {
        // A CR followed immediately by LF is one Enter. Any other byte clears
        // the pending swallow.
        if self.swallow_lf {
            self.swallow_lf = false;
            if byte == b'\n' {
                return;
            }
        }
        match &mut self.state {
            DecoderState::Ground => self.ground(byte, out),
            DecoderState::Utf8 { buf, len, expected } => {
                if (byte & 0xC0) != 0x80 {
                    self.state = DecoderState::Ground;
                    out.push(InputEvent::Malformed);
                    self.ground(byte, out);
                    return;
                }
                buf[*len] = byte;
                *len += 1;
                if *len == *expected {
                    let decoded = std::str::from_utf8(&buf[..*len])
                        .ok()
                        .and_then(|text| text.chars().next());
                    self.state = DecoderState::Ground;
                    match decoded {
                        Some(ch) => out.push(InputEvent::Key(Key::Char(ch))),
                        None => out.push(InputEvent::Malformed),
                    }
                }
            }
            DecoderState::Esc => self.escape(byte, out),
            DecoderState::Csi {
                buf,
                total,
                too_long,
            } => {
                *total += 1;
                if *too_long || *total > MAX_SEQUENCE_BYTES {
                    *too_long = true;
                    if (0x40..=0x7e).contains(&byte) {
                        self.state = DecoderState::Ground;
                    }
                    return;
                }
                if (0x40..=0x7e).contains(&byte) {
                    let mut params = std::mem::take(buf);
                    params.push(byte);
                    self.state = DecoderState::Ground;
                    self.finish_csi(&params, out);
                } else {
                    buf.push(byte);
                }
            }
            DecoderState::Ss3 => {
                self.state = DecoderState::Ground;
                match byte {
                    b'A' => out.push(InputEvent::Key(Key::Up)),
                    b'B' => out.push(InputEvent::Key(Key::Down)),
                    b'C' => out.push(InputEvent::Key(Key::Right)),
                    b'D' => out.push(InputEvent::Key(Key::Left)),
                    b'H' => out.push(InputEvent::Key(Key::Home)),
                    b'F' => out.push(InputEvent::Key(Key::End)),
                    _ => {}
                }
            }
            DecoderState::Paste {
                data,
                overflow,
                match_len,
            } => {
                let expected = PASTE_END[*match_len];
                if byte == expected {
                    *match_len += 1;
                    if *match_len == PASTE_END.len() {
                        let is_overflow = *overflow;
                        let mut payload = std::mem::take(data);
                        self.state = DecoderState::Ground;
                        if !is_overflow {
                            payload = normalize_paste(&payload);
                        }
                        let text = if is_overflow {
                            String::new()
                        } else {
                            String::from_utf8_lossy(&payload).into_owned()
                        };
                        out.push(InputEvent::Paste {
                            text,
                            overflow: is_overflow,
                        });
                    }
                    return;
                }
                // The partial fence bytes are ordinary paste data.
                if *match_len > 0 {
                    let prefix = &PASTE_END[..*match_len];
                    if !*overflow {
                        data.extend_from_slice(prefix);
                    }
                    *match_len = 0;
                }
                if byte == PASTE_END[0] {
                    *match_len = 1;
                    return;
                }
                if !*overflow {
                    if data.len() + 1 > MAX_PASTE_BYTES {
                        *overflow = true;
                        data.clear();
                    } else {
                        data.push(byte);
                    }
                }
            }
        }
    }

    fn ground(&mut self, byte: u8, out: &mut Vec<InputEvent>) {
        match byte {
            0x1b => self.state = DecoderState::Esc,
            b'\r' => {
                self.swallow_lf = true;
                out.push(InputEvent::Key(Key::Enter));
            }
            b'\n' => out.push(InputEvent::Key(Key::Enter)),
            b'\t' => out.push(InputEvent::Key(Key::Tab)),
            0x7f | 0x08 => out.push(InputEvent::Key(Key::Backspace)),
            0x01 => out.push(InputEvent::Key(Key::CtrlA)),
            0x02 => out.push(InputEvent::Key(Key::CtrlB)),
            0x03 => out.push(InputEvent::Key(Key::CtrlC)),
            0x04 => out.push(InputEvent::Key(Key::CtrlD)),
            0x05 => out.push(InputEvent::Key(Key::CtrlE)),
            0x06 => out.push(InputEvent::Key(Key::CtrlF)),
            0x0b => out.push(InputEvent::Key(Key::CtrlK)),
            0x0c => out.push(InputEvent::Key(Key::CtrlL)),
            0x12 => out.push(InputEvent::Key(Key::CtrlR)),
            0x15 => out.push(InputEvent::Key(Key::CtrlU)),
            0x17 => out.push(InputEvent::Key(Key::CtrlW)),
            0x19 => out.push(InputEvent::Key(Key::CtrlY)),
            0x00 => {}
            0x20..=0x7e => out.push(InputEvent::Key(Key::Char(byte as char))),
            0x80..=0xff => {
                let expected = match byte {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => {
                        out.push(InputEvent::Malformed);
                        return;
                    }
                };
                let mut buf = [0u8; 4];
                buf[0] = byte;
                self.state = DecoderState::Utf8 {
                    buf,
                    len: 1,
                    expected,
                };
            }
            _ => {}
        }
    }

    fn escape(&mut self, byte: u8, out: &mut Vec<InputEvent>) {
        match byte {
            b'[' => {
                self.state = DecoderState::Csi {
                    buf: Vec::new(),
                    total: 2,
                    too_long: false,
                };
            }
            b'O' => self.state = DecoderState::Ss3,
            b'b' | b'B' => {
                self.state = DecoderState::Ground;
                out.push(InputEvent::Key(Key::AltB));
            }
            b'f' | b'F' => {
                self.state = DecoderState::Ground;
                out.push(InputEvent::Key(Key::AltF));
            }
            0x1b => out.push(InputEvent::Key(Key::Escape)),
            _ => {
                // Unsupported Alt+key sequence: discard as one sequence.
                self.state = DecoderState::Ground;
            }
        }
    }

    fn finish_csi(&mut self, params: &[u8], out: &mut Vec<InputEvent>) {
        let Some((&final_byte, body)) = params.split_last() else {
            return;
        };
        let body_str = std::str::from_utf8(body).ok();
        match final_byte {
            b'A' => out.push(InputEvent::Key(Key::Up)),
            b'B' => out.push(InputEvent::Key(Key::Down)),
            b'C' => {
                let key = match body_str {
                    Some("1;5") | Some("5") => Key::CtrlRight,
                    _ if body_str.is_some_and(|s| s.ends_with(";5")) => Key::CtrlRight,
                    _ => Key::Right,
                };
                out.push(InputEvent::Key(key));
            }
            b'D' => {
                let key = match body_str {
                    Some("1;5") | Some("5") => Key::CtrlLeft,
                    _ if body_str.is_some_and(|s| s.ends_with(";5")) => Key::CtrlLeft,
                    _ => Key::Left,
                };
                out.push(InputEvent::Key(key));
            }
            b'H' => out.push(InputEvent::Key(Key::Home)),
            b'F' => out.push(InputEvent::Key(Key::End)),
            b'~' => match body_str {
                Some("1") | Some("7") => out.push(InputEvent::Key(Key::Home)),
                Some("4") | Some("8") => out.push(InputEvent::Key(Key::End)),
                Some("3") => out.push(InputEvent::Key(Key::Delete)),
                Some("200") => {
                    self.state = DecoderState::Paste {
                        data: Vec::new(),
                        overflow: false,
                        match_len: 0,
                    };
                }
                _ => {
                    // Ignore 201~ outside paste and unknown tilde sequences.
                }
            },
            _ => {}
        }
    }

    /// Resolves ambiguous input after the 40 ms idle timeout.
    pub(crate) fn flush_timeout(&mut self, out: &mut Vec<InputEvent>) {
        match std::mem::replace(&mut self.state, DecoderState::Ground) {
            DecoderState::Esc => out.push(InputEvent::Key(Key::Escape)),
            DecoderState::Utf8 { .. } => out.push(InputEvent::Malformed),
            DecoderState::Paste {
                data,
                overflow,
                match_len,
            } => {
                // A paste never resolves on idle; partial fence bytes stay data.
                self.state = DecoderState::Paste {
                    data,
                    overflow,
                    match_len,
                };
            }
            DecoderState::Csi { .. } | DecoderState::Ss3 | DecoderState::Ground => {}
        }
    }

    /// Flushes at EOF, discarding any interrupted paste.
    pub(crate) fn finish(&mut self, out: &mut Vec<InputEvent>) {
        match std::mem::replace(&mut self.state, DecoderState::Ground) {
            DecoderState::Esc => out.push(InputEvent::Key(Key::Escape)),
            DecoderState::Utf8 { .. } => out.push(InputEvent::Malformed),
            DecoderState::Paste { .. } => out.push(InputEvent::PasteAborted),
            DecoderState::Csi { .. } | DecoderState::Ss3 | DecoderState::Ground => {}
        }
    }
}

fn normalize_paste(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                    index += 1;
                }
                out.push(b'\n');
            }
            other => out.push(other),
        }
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_chunks(chunks: &[&[u8]]) -> Vec<InputEvent> {
        let mut decoder = KeyDecoder::new();
        let mut out = Vec::new();
        for chunk in chunks {
            decoder.feed(chunk, &mut out);
        }
        out
    }

    #[test]
    fn every_escape_family_decodes_across_all_byte_splits() {
        let cases: [(&[u8], Key); 10] = [
            (b"\x1b[A", Key::Up),
            (b"\x1b[B", Key::Down),
            (b"\x1b[C", Key::Right),
            (b"\x1b[D", Key::Left),
            (b"\x1bOA", Key::Up),
            (b"\x1bOB", Key::Down),
            (b"\x1b[H", Key::Home),
            (b"\x1b[F", Key::End),
            (b"\x1b[3~", Key::Delete),
            (b"\x1b[1;5C", Key::CtrlRight),
        ];
        for (bytes, expected) in cases {
            for split in 0..=bytes.len() {
                let events = decode_chunks(&[&bytes[..split], &bytes[split..]]);
                assert_eq!(
                    events,
                    vec![InputEvent::Key(expected)],
                    "bytes {:?} split at {split}",
                    bytes
                );
            }
        }
        assert_eq!(
            decode_chunks(&[b"\x1b[5D"]),
            vec![InputEvent::Key(Key::CtrlLeft)]
        );
        assert_eq!(
            decode_chunks(&[b"\x1b[7~"]),
            vec![InputEvent::Key(Key::Home)]
        );
        assert_eq!(
            decode_chunks(&[b"\x1b[4~"]),
            vec![InputEvent::Key(Key::End)]
        );
    }

    #[test]
    fn crlf_lf_and_controls_map_once() {
        assert_eq!(decode_chunks(&[b"\r\n"]), vec![InputEvent::Key(Key::Enter)]);
        assert_eq!(
            decode_chunks(&[b"\r", b"\n\r"]),
            vec![InputEvent::Key(Key::Enter), InputEvent::Key(Key::Enter)]
        );
        assert_eq!(
            decode_chunks(&[b"\x01\x02\x03\x04\x05\x06\x0b\x0c\x12\x15\x17\x19"]),
            vec![
                InputEvent::Key(Key::CtrlA),
                InputEvent::Key(Key::CtrlB),
                InputEvent::Key(Key::CtrlC),
                InputEvent::Key(Key::CtrlD),
                InputEvent::Key(Key::CtrlE),
                InputEvent::Key(Key::CtrlF),
                InputEvent::Key(Key::CtrlK),
                InputEvent::Key(Key::CtrlL),
                InputEvent::Key(Key::CtrlR),
                InputEvent::Key(Key::CtrlU),
                InputEvent::Key(Key::CtrlW),
                InputEvent::Key(Key::CtrlY),
            ]
        );
        assert_eq!(decode_chunks(&[b"\x1bb"]), vec![InputEvent::Key(Key::AltB)]);
        assert_eq!(decode_chunks(&[b"\x1bf"]), vec![InputEvent::Key(Key::AltF)]);
        assert!(decode_chunks(&[b"\x00\x07"]).is_empty());
    }

    #[test]
    fn utf8_scalars_split_combining_and_malformed_sequences() {
        let text = "a\u{4e2d}e\u{301}\u{1f600}";
        let bytes = text.as_bytes();
        let expected: Vec<InputEvent> = text
            .chars()
            .map(|ch| InputEvent::Key(Key::Char(ch)))
            .collect();
        for split in 0..=bytes.len() {
            let events = decode_chunks(&[&bytes[..split], &bytes[split..]]);
            assert_eq!(events, expected, "split at {split}");
        }
        assert_eq!(decode_chunks(&[b"\xff"]), vec![InputEvent::Malformed]);
        assert_eq!(
            decode_chunks(&[b"\xed\xa0\x80"]),
            vec![InputEvent::Malformed]
        );
        let mut decoder = KeyDecoder::new();
        let mut out = Vec::new();
        decoder.feed(&[0xe4, 0xb8], &mut out);
        assert!(out.is_empty());
        decoder.flush_timeout(&mut out);
        assert_eq!(out, vec![InputEvent::Malformed]);
    }

    #[test]
    fn escape_timeout_and_incomplete_sequences_never_insert_bytes() {
        let mut decoder = KeyDecoder::new();
        let mut out = Vec::new();
        decoder.feed(b"\x1b", &mut out);
        assert!(out.is_empty());
        decoder.flush_timeout(&mut out);
        assert_eq!(out, vec![InputEvent::Key(Key::Escape)]);
        let mut decoder = KeyDecoder::new();
        let mut out = Vec::new();
        decoder.feed(b"\x1b[1;", &mut out);
        decoder.flush_timeout(&mut out);
        assert!(out.is_empty());
        let mut decoder = KeyDecoder::new();
        let mut out = Vec::new();
        decoder.feed(b"\x1b[", &mut out);
        decoder.feed(&[b'9'; 40], &mut out);
        decoder.feed(b"~abc", &mut out);
        assert_eq!(
            out,
            vec![
                InputEvent::Key(Key::Char('a')),
                InputEvent::Key(Key::Char('b')),
                InputEvent::Key(Key::Char('c')),
            ]
        );
    }

    #[test]
    fn bracketed_paste_normalizes_newlines_and_requires_exact_fence() {
        let events = decode_chunks(&[b"\x1b[200~a\r\nb\rc\x1b[201~x"]);
        assert_eq!(
            events,
            vec![
                InputEvent::Paste {
                    text: "a\nb\nc".to_string(),
                    overflow: false,
                },
                InputEvent::Key(Key::Char('x')),
            ]
        );
        let fence = b"\x1b[201~";
        for split in 1..fence.len() {
            let mut input = b"\x1b[200~abc".to_vec();
            input.extend_from_slice(&fence[..split]);
            input.extend_from_slice(&fence[split..]);
            assert_eq!(
                decode_chunks(&[input.as_slice()]),
                vec![InputEvent::Paste {
                    text: "abc".to_string(),
                    overflow: false,
                }]
            );
        }
        let big = vec![b'x'; MAX_EDIT_BYTES + 10];
        let mut input = b"\x1b[200~".to_vec();
        input.extend_from_slice(&big);
        input.extend_from_slice(b"\x1b[201~");
        assert_eq!(
            decode_chunks(&[input.as_slice()]),
            vec![InputEvent::Paste {
                text: String::new(),
                overflow: true,
            }]
        );
        let mut decoder = KeyDecoder::new();
        let mut out = Vec::new();
        decoder.feed(b"\x1b[200~partial", &mut out);
        decoder.finish(&mut out);
        assert_eq!(out, vec![InputEvent::PasteAborted]);
    }
}
