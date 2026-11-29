//! Isolated out-of-process parser worker and transport protocol.
//!
//! Untrusted document parsing runs inside a separate OS child process
//! (`vjs lsp --parse-worker`) over bounded `Content-Length` stdio frames so any
//! `swc_ecma_parser` stack overflow (`SIGABRT` / `SIGSEGV`) terminates only
//! the disposable worker child, which is immediately reaped and lazily
//! respawned on the next request.

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use deno_ast::MediaType;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::backend::{
    ParsedSyntaxResult, parse_and_extract_in_process, parser_resource_limit_result,
};
use crate::server::{MAX_DOCUMENT_BYTES, MAX_URI_BYTES};
use crate::transport::{TransportError, read_message_bounded, write_message_bounded};

/// Maximum `Content-Length` frame payload exchanged with the parse worker (4 MiB).
pub const MAX_PARSE_WORKER_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Grace period when waiting for an idle worker to exit after closing stdin.
const WORKER_SHUTDOWN_GRACE: Duration = Duration::from_millis(200);

/// Error returned by [`run_parse_worker_stdio`].
#[derive(Debug, Error)]
pub enum LspError {
    /// Framing or I/O failure on the stdio channel.
    #[error("{0}")]
    Transport(#[from] TransportError),
    /// JSON serialization or deserialization failure.
    #[error("parse worker JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// External command used by [`crate::LspOptions`] to spawn the isolated parse worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseWorkerCommand {
    /// Executable path to spawn (typically `std::env::current_exe()`).
    pub program: PathBuf,
    /// Arguments passed to `program` (typically `["lsp", "--parse-worker"]`).
    pub args: Vec<String>,
}

/// Serializable media type tag forwarded to the stateless parse worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum WorkerMediaType {
    TypeScript,
    Mts,
    Cts,
    JavaScript,
    Mjs,
    Cjs,
    Tsx,
    Jsx,
}

impl From<MediaType> for WorkerMediaType {
    fn from(value: MediaType) -> Self {
        match value {
            MediaType::TypeScript => Self::TypeScript,
            MediaType::Mts => Self::Mts,
            MediaType::Cts => Self::Cts,
            MediaType::JavaScript => Self::JavaScript,
            MediaType::Mjs => Self::Mjs,
            MediaType::Cjs => Self::Cjs,
            MediaType::Tsx => Self::Tsx,
            MediaType::Jsx => Self::Jsx,
            _ => Self::TypeScript,
        }
    }
}

impl From<WorkerMediaType> for MediaType {
    fn from(value: WorkerMediaType) -> Self {
        match value {
            WorkerMediaType::TypeScript => Self::TypeScript,
            WorkerMediaType::Mts => Self::Mts,
            WorkerMediaType::Cts => Self::Cts,
            WorkerMediaType::JavaScript => Self::JavaScript,
            WorkerMediaType::Mjs => Self::Mjs,
            WorkerMediaType::Cjs => Self::Cjs,
            WorkerMediaType::Tsx => Self::Tsx,
            WorkerMediaType::Jsx => Self::Jsx,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ParseWorkerRequest {
    pub uri: String,
    pub media_type: WorkerMediaType,
    #[serde(with = "compact_wire_str")]
    pub text: String,
}

/// Runs the stateless stdio parse-worker loop used by `vjs lsp --parse-worker`.
///
/// Reads `Content-Length`-framed JSON parse requests (`<= 4 MiB`) from stdin,
/// runs [`parse_and_extract_in_process`], and writes framed JSON
/// [`ParsedSyntaxResult`] responses to stdout. Performs zero filesystem,
/// network, manifest, or JS execution I/O.
pub fn run_parse_worker_stdio() -> Result<(), LspError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = stdout.lock();
    run_parse_worker_with_io(reader, writer)
}

pub(crate) fn run_parse_worker_with_io<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
) -> Result<(), LspError> {
    while let Some(raw) = read_message_bounded(&mut reader, MAX_PARSE_WORKER_FRAME_BYTES)? {
        let req: ParseWorkerRequest = serde_json::from_slice(&raw)?;
        let result = if req.uri.len() > MAX_URI_BYTES || req.text.len() > MAX_DOCUMENT_BYTES {
            parser_resource_limit_result()
        } else {
            parse_and_extract_in_process(&req.uri, req.media_type.into(), &req.text)
        };

        let mut encoded = serde_json::to_vec(&result)?;
        if encoded.len() > MAX_PARSE_WORKER_FRAME_BYTES {
            encoded = serde_json::to_vec(&parser_resource_limit_result())?;
        }
        write_message_bounded(&mut writer, &encoded, MAX_PARSE_WORKER_FRAME_BYTES)?;
    }
    Ok(())
}

/// Lazy, persistent subprocess parse worker that isolates `deno_ast` crashes
/// and automatically reaps and respawns on worker failure.
#[derive(Debug)]
pub(crate) struct SubprocessParseWorker {
    command: ParseWorkerCommand,
    active: Mutex<Option<ActiveWorker>>,
}

#[derive(Debug)]
struct ActiveWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
}

enum ExchangeError {
    Write(TransportError),
    Read,
    Protocol,
}

impl SubprocessParseWorker {
    pub(crate) fn new(command: ParseWorkerCommand) -> Self {
        Self {
            command,
            active: Mutex::new(None),
        }
    }

    pub(crate) fn parse(&self, uri: &str, media_type: MediaType, text: &str) -> ParsedSyntaxResult {
        let req = ParseWorkerRequest {
            uri: uri.to_owned(),
            media_type: WorkerMediaType::from(media_type),
            text: text.to_owned(),
        };
        let Ok(req_bytes) = serde_json::to_vec(&req) else {
            return parser_resource_limit_result();
        };
        if req_bytes.len() > MAX_PARSE_WORKER_FRAME_BYTES {
            return parser_resource_limit_result();
        }

        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        for attempt in 0..2 {
            if guard.is_none() {
                match ActiveWorker::spawn(&self.command) {
                    Ok(worker) => *guard = Some(worker),
                    Err(_) => return parser_resource_limit_result(),
                }
            }
            let Some(worker) = guard.as_mut() else {
                return parser_resource_limit_result();
            };

            match worker.exchange(&req_bytes) {
                Ok(parsed) => return parsed,
                // If an idle worker died before this request was written,
                // reap it and retry once with a fresh worker.
                Err(ExchangeError::Write(TransportError::Io(ref err)))
                    if attempt == 0 && err.kind() == io::ErrorKind::BrokenPipe =>
                {
                    drop(guard.take());
                }
                Err(_) => {
                    // Reap the crashed/errored worker immediately (zero zombies)
                    // and leave `active` empty so the next request respawns lazily.
                    drop(guard.take());
                    return parser_resource_limit_result();
                }
            }
        }

        parser_resource_limit_result()
    }
}

impl ActiveWorker {
    fn spawn(command: &ParseWorkerCommand) -> io::Result<Self> {
        let mut cmd = Command::new(&command.program);
        cmd.args(&command.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "missing worker stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "missing worker stdout"))?;
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout: Some(BufReader::new(stdout)),
        })
    }

    fn exchange(&mut self, req_bytes: &[u8]) -> Result<ParsedSyntaxResult, ExchangeError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or(ExchangeError::Write(TransportError::UnexpectedEof))?;
        write_message_bounded(stdin, req_bytes, MAX_PARSE_WORKER_FRAME_BYTES)
            .map_err(ExchangeError::Write)?;

        let stdout = self.stdout.as_mut().ok_or(ExchangeError::Read)?;
        match read_message_bounded(stdout, MAX_PARSE_WORKER_FRAME_BYTES) {
            Ok(Some(raw)) => serde_json::from_slice::<ParsedSyntaxResult>(&raw)
                .map_err(|_| ExchangeError::Protocol),
            Ok(None) | Err(_) => Err(ExchangeError::Read),
        }
    }
}

impl Drop for ActiveWorker {
    fn drop(&mut self) {
        // Close pipes first so a healthy worker observes EOF on stdin and exits
        // cleanly without waiting on stdout.
        drop(self.stdin.take());
        drop(self.stdout.take());

        let deadline = Instant::now() + WORKER_SHUTDOWN_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Serde helper that emits normal strings directly as JSON strings, while
/// switching to compact `{"b64":"..."}` encoding only when JSON escape
/// expansion (for example millions of `\x01` -> `\u0001` escapes) would make
/// the JSON string larger than base64. Accepts both formats when deserializing.
pub(crate) mod compact_wire_str {
    use std::fmt;

    use serde::de::{self, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        if needs_compact_encoding(value) {
            let mut map = serializer.serialize_map(Some(1))?;
            map.serialize_entry("b64", &encode_base64(value.as_bytes()))?;
            map.end()
        } else {
            serializer.serialize_str(value)
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<String, D::Error> {
        struct WireStringVisitor;

        impl<'de> Visitor<'de> for WireStringVisitor {
            type Value = String;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON string or {\"b64\": \"...\"} object")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(v.to_owned())
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(v)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut b64: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "b64" {
                        if b64.is_some() {
                            return Err(de::Error::duplicate_field("b64"));
                        }
                        b64 = Some(map.next_value()?);
                    } else {
                        return Err(de::Error::unknown_field(&key, &["b64"]));
                    }
                }
                let encoded = b64.ok_or_else(|| de::Error::missing_field("b64"))?;
                let bytes = decode_base64(&encoded).map_err(de::Error::custom)?;
                String::from_utf8(bytes)
                    .map_err(|_| de::Error::custom("decoded base64 payload is not valid UTF-8"))
            }
        }

        deserializer.deserialize_any(WireStringVisitor)
    }

    fn needs_compact_encoding(value: &str) -> bool {
        if value.len() < 64 * 1024 {
            return false;
        }
        let escape_count = value
            .bytes()
            .filter(|&b| b < 0x20 || b == b'"' || b == b'\\')
            .count();
        let estimated_json_len = value.len().saturating_add(escape_count.saturating_mul(5));
        let b64_len = value.len().div_ceil(3).saturating_mul(4).saturating_add(12);
        estimated_json_len > b64_len && estimated_json_len > 512 * 1024
    }

    const B64_ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub(super) fn encode_base64(input: &[u8]) -> String {
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        let (chunks, rem) = input.as_chunks::<3>();

        for chunk in chunks {
            let b0 = chunk[0] as usize;
            let b1 = chunk[1] as usize;
            let b2 = chunk[2] as usize;
            out.push(B64_ALPHABET[b0 >> 2] as char);
            out.push(B64_ALPHABET[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
            out.push(B64_ALPHABET[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
            out.push(B64_ALPHABET[b2 & 0x3f] as char);
        }

        match rem {
            [b0] => {
                let b0 = *b0 as usize;
                out.push(B64_ALPHABET[b0 >> 2] as char);
                out.push(B64_ALPHABET[(b0 & 0x03) << 4] as char);
                out.push('=');
                out.push('=');
            }
            [b0, b1] => {
                let b0 = *b0 as usize;
                let b1 = *b1 as usize;
                out.push(B64_ALPHABET[b0 >> 2] as char);
                out.push(B64_ALPHABET[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
                out.push(B64_ALPHABET[(b1 & 0x0f) << 2] as char);
                out.push('=');
            }
            _ => {}
        }

        out
    }

    pub(super) fn decode_base64(input: &str) -> Result<Vec<u8>, &'static str> {
        let bytes = input.as_bytes();
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        if !bytes.len().is_multiple_of(4) {
            return Err("invalid base64 length");
        }

        let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
        let (chunks, _) = bytes.as_chunks::<4>();
        let num_chunks = chunks.len();
        for (idx, chunk) in chunks.iter().enumerate() {
            let is_last = idx + 1 == num_chunks;
            let v0 = decode_b64_digit(chunk[0])?;
            let v1 = decode_b64_digit(chunk[1])?;
            match (chunk[2], chunk[3]) {
                (b'=', b'=') if is_last => {
                    if v1 & 0x0f != 0 {
                        return Err("non-canonical base64 padding bits");
                    }
                    out.push((v0 << 2) | (v1 >> 4));
                }
                (c2, b'=') if is_last && c2 != b'=' => {
                    let v2 = decode_b64_digit(c2)?;
                    if v2 & 0x03 != 0 {
                        return Err("non-canonical base64 padding bits");
                    }
                    out.push((v0 << 2) | (v1 >> 4));
                    out.push(((v1 & 0x0f) << 4) | (v2 >> 2));
                }
                (b'=', _) | (_, b'=') => {
                    return Err("misplaced base64 padding");
                }
                (c2, c3) => {
                    let v2 = decode_b64_digit(c2)?;
                    let v3 = decode_b64_digit(c3)?;
                    out.push((v0 << 2) | (v1 >> 4));
                    out.push(((v1 & 0x0f) << 4) | (v2 >> 2));
                    out.push(((v2 & 0x03) << 6) | v3);
                }
            }
        }
        Ok(out)
    }

    fn decode_b64_digit(b: u8) -> Result<u8, &'static str> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 byte"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::compact_wire_str::{decode_base64, encode_base64};
    use super::*;

    #[test]
    fn base64_and_compact_wire_str_roundtrip_normal_and_control_heavy_payloads() {
        for sample in ["", "a", "ab", "abc", "hello 😀\n\x01\x7f"] {
            let encoded = encode_base64(sample.as_bytes());
            let decoded = decode_base64(&encoded).expect("decode");
            assert_eq!(decoded, sample.as_bytes());
        }
        assert!(decode_base64("YQ=").is_err());
        assert!(decode_base64("YR==").is_err());
        assert!(decode_base64("YQ==AAAA").is_err());
        assert!(decode_base64("!!!!").is_err());

        let normal = ParseWorkerRequest {
            uri: "file:///a.ts".to_owned(),
            media_type: WorkerMediaType::TypeScript,
            text: "const x = 1;".to_owned(),
        };
        let normal_json = serde_json::to_string(&normal).expect("serialize normal");
        assert!(normal_json.contains("\"text\":\"const x = 1;\""));
        let decoded_normal: ParseWorkerRequest =
            serde_json::from_str(&normal_json).expect("deserialize normal");
        assert_eq!(decoded_normal.text, normal.text);

        let control_heavy = ParseWorkerRequest {
            uri: "file:///ctrl.ts".to_owned(),
            media_type: WorkerMediaType::TypeScript,
            text: format!("import \"VAEL:{}\";\n", "\x01".repeat(1_900_000)),
        };
        let compact_bytes = serde_json::to_vec(&control_heavy).expect("serialize compact");
        assert!(compact_bytes.len() <= MAX_PARSE_WORKER_FRAME_BYTES);
        let decoded_compact: ParseWorkerRequest =
            serde_json::from_slice(&compact_bytes).expect("deserialize compact");
        assert_eq!(decoded_compact.text, control_heavy.text);
    }

    #[test]
    fn worker_io_loop_roundtrips_requests_and_enforces_frame_limit() {
        let mut input = Vec::new();
        let req1 = ParseWorkerRequest {
            uri: "file:///ok.ts".to_owned(),
            media_type: WorkerMediaType::TypeScript,
            text: "import { readTextFile } from \"vael:fs\";\nexport const x = readTextFile;\n"
                .to_owned(),
        };
        let req2 = ParseWorkerRequest {
            uri: "file:///enum.ts".to_owned(),
            media_type: WorkerMediaType::TypeScript,
            text: "export enum Color { Red }\n".to_owned(),
        };
        write_message_bounded(
            &mut input,
            &serde_json::to_vec(&req1).expect("ser1"),
            MAX_PARSE_WORKER_FRAME_BYTES,
        )
        .expect("write1");
        write_message_bounded(
            &mut input,
            &serde_json::to_vec(&req2).expect("ser2"),
            MAX_PARSE_WORKER_FRAME_BYTES,
        )
        .expect("write2");

        let mut output = Vec::new();
        run_parse_worker_with_io(Cursor::new(input), &mut output).expect("worker loop");

        let mut out_reader = Cursor::new(output);
        let r1: ParsedSyntaxResult = serde_json::from_slice(
            &read_message_bounded(&mut out_reader, MAX_PARSE_WORKER_FRAME_BYTES)
                .expect("read1")
                .expect("frame1"),
        )
        .expect("de1");
        assert!(r1.syntax_diagnostics.is_empty());
        assert_eq!(r1.imports.len(), 1);
        assert_eq!(r1.imports[0].specifier, "vael:fs");
        assert!(r1.bindings.contains_key("readTextFile"));

        let r2: ParsedSyntaxResult = serde_json::from_slice(
            &read_message_bounded(&mut out_reader, MAX_PARSE_WORKER_FRAME_BYTES)
                .expect("read2")
                .expect("frame2"),
        )
        .expect("de2");
        assert_eq!(r2.syntax_diagnostics.len(), 1);
        assert_eq!(
            r2.syntax_diagnostics[0].code.as_deref(),
            Some("non-erasable-typescript")
        );
        assert!(
            read_message_bounded(&mut out_reader, MAX_PARSE_WORKER_FRAME_BYTES)
                .expect("eof")
                .is_none()
        );

        let oversized = format!(
            "Content-Length: {}\r\n\r\n",
            MAX_PARSE_WORKER_FRAME_BYTES + 1
        );
        let mut out2 = Vec::new();
        let err = run_parse_worker_with_io(Cursor::new(oversized.into_bytes()), &mut out2)
            .expect_err("oversized frame rejected");
        assert!(matches!(
            err,
            LspError::Transport(TransportError::MessageTooLarge { .. })
        ));
    }
}
