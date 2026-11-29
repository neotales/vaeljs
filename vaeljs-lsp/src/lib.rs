//! Engine-neutral Language Server Protocol (LSP) server for VaelJS.
//!
//! `vaeljs-lsp` provides a synchronous JSON-RPC 2.0 language server over stdio
//! (or any generic `BufRead` + `Write` pair) with zero JavaScript engine and
//! zero `tokio` dependencies.
//!
//! # Architecture
//!
//! * [`transport`]: Bounded `Content-Length` framing (`MAX_MESSAGE_BYTES`,
//!   `MAX_HEADER_LINES`).
//! * [`dts_index`]: Index of all 74 `Profile::V8` `.d.ts` modules (`35`
//!   `vael:*` and `39` `node:*`) parsed from `vaeljs-dts`.
//! * [`backend`]: Pluggable [`TypeCheckerBackend`]
//!   trait and built-in [`VaelBuiltinBackend`].
//! * [`server`]: Stateful [`LspServer`] enforcing document
//!   bounds (`MAX_OPEN_DOCUMENTS`, `MAX_DOCUMENT_BYTES`) and LSP lifecycle rules.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod backend;
pub mod dts_index;
pub mod protocol;
pub mod server;
pub mod transport;

use std::io::{self, BufRead, BufReader, Write};

pub use backend::{DocumentContext, TypeCheckerBackend, VaelBuiltinBackend};
pub use server::{LspServer, MAX_DOCUMENT_BYTES, MAX_OPEN_DOCUMENTS, RunOutcome};
pub use transport::{
    MAX_HEADER_LINES, MAX_MESSAGE_BYTES, TransportError, read_message, write_message,
};

/// Runs the built-in VaelJS LSP server over standard input and standard output.
///
/// Returns `Ok(RunOutcome { clean_exit })` on EOF or `exit` notification.
pub fn run_stdio() -> Result<RunOutcome, TransportError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = stdout.lock();
    run_with_io(reader, writer)
}

/// Runs the built-in VaelJS LSP server over arbitrary `reader` and `writer`
/// streams.
pub fn run_with_io<R: BufRead, W: Write>(
    reader: R,
    writer: W,
) -> Result<RunOutcome, TransportError> {
    let mut server = LspServer::new(VaelBuiltinBackend::new());
    server.run(reader, writer)
}
