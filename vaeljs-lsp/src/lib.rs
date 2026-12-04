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
//! * [`dts_index`]: Index of embedded `.d.ts` modules (`Profile::V8` or
//!   `Profile::Lite`) parsed from `vaeljs-dts`.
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
mod worker;

use std::io::{self, BufRead, BufReader, Write};

pub use backend::{
    BindingKind, DocumentContext, ExportedFromSpecInfo, ImportSite, ImportSiteKind,
    ImportedBinding, ImportedSpecInfo, LspOptions, MAX_AST_DEPTH, MAX_DIAGNOSTIC_PREVIEW_CHARS,
    MAX_DIAGNOSTICS_PER_DOC, MAX_SYNTAX_NESTING_DEPTH, ParsedSyntaxResult, TypeCheckerBackend,
    VaelBuiltinBackend, parse_and_extract_in_process,
};
pub use server::{
    LspServer, MAX_CONTENT_CHANGES, MAX_DOCUMENT_BYTES, MAX_INCREMENTAL_CHANGES,
    MAX_LANGUAGE_ID_BYTES, MAX_OPEN_DOCUMENTS, MAX_PUBLISH_DIAGNOSTICS_BYTES, MAX_URI_BYTES,
    RunOutcome,
};
pub use transport::{
    MAX_HEADER_LINES, MAX_MESSAGE_BYTES, TransportError, read_message, read_message_bounded,
    write_message, write_message_bounded,
};
pub use worker::{
    LspError, MAX_PARSE_WORKER_FRAME_BYTES, ParseWorkerCommand, run_parse_worker_stdio,
};

/// Runs the built-in VaelJS LSP server over standard input and standard output
/// with default [`LspOptions`].
///
/// Returns `Ok(RunOutcome { clean_exit })` on EOF or `exit` notification.
pub fn run_stdio() -> Result<RunOutcome, TransportError> {
    run_stdio_with_options(LspOptions::default())
}

/// Runs the built-in VaelJS LSP server over standard input and standard output
/// using `options`.
pub fn run_stdio_with_options(options: LspOptions) -> Result<RunOutcome, TransportError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let reader = BufReader::new(stdin.lock());
    let writer = stdout.lock();
    run_with_io_and_options(reader, writer, options)
}

/// Runs the built-in VaelJS LSP server over arbitrary `reader` and `writer`
/// streams with default [`LspOptions`].
pub fn run_with_io<R: BufRead, W: Write>(
    reader: R,
    writer: W,
) -> Result<RunOutcome, TransportError> {
    run_with_io_and_options(reader, writer, LspOptions::default())
}

/// Runs the built-in VaelJS LSP server over arbitrary `reader` and `writer`
/// streams using `options`.
pub fn run_with_io_and_options<R: BufRead, W: Write>(
    reader: R,
    writer: W,
    options: LspOptions,
) -> Result<RunOutcome, TransportError> {
    let mut server = LspServer::new(VaelBuiltinBackend::with_options(options));
    server.run(reader, writer)
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
#[allow(missing_docs)]
mod readme_doctests {}
