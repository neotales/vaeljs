//! Synchronous JSON-RPC 2.0 LSP server loop and document store.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::backend::{DocumentContext, TypeCheckerBackend, uri_to_file_path};
use crate::protocol::{
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, InitializeParams, PublishDiagnosticsParams,
    TextDocumentPositionParams, apply_content_change,
};
use crate::transport::{TransportError, read_message, write_json};

/// Maximum number of simultaneously open documents tracked by [`LspServer`].
pub const MAX_OPEN_DOCUMENTS: usize = 256;

/// Maximum UTF-8 byte size of any single open document (2 MiB).
pub const MAX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const SERVER_NOT_INITIALIZED: i64 = -32002;

/// Outcome returned when [`LspServer::run`] finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    /// `true` on clean EOF or `exit` following `shutdown`; `false` on `exit`
    /// received before `shutdown`.
    pub clean_exit: bool,
}

#[derive(Debug, Clone)]
struct OpenDocument {
    language_id: String,
    version: i64,
    text: String,
}

/// Stateful JSON-RPC 2.0 Language Server Protocol server parameterized over a
/// [`TypeCheckerBackend`].
#[derive(Debug)]
pub struct LspServer<B: TypeCheckerBackend> {
    backend: B,
    initialized: bool,
    shutdown_received: bool,
    workspace_roots: Vec<PathBuf>,
    documents: HashMap<String, OpenDocument>,
}

impl<B: TypeCheckerBackend> LspServer<B> {
    /// Creates a new [`LspServer`] backed by `backend`.
    #[must_use]
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            initialized: false,
            shutdown_received: false,
            workspace_roots: Vec::new(),
            documents: HashMap::new(),
        }
    }

    /// Runs the synchronous LSP message loop over `reader` and `writer` until
    /// EOF or an `exit` notification.
    pub fn run<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> Result<RunOutcome, TransportError> {
        while let Some(raw_payload) = read_message(&mut reader)? {
            let message: Value = match serde_json::from_slice(&raw_payload) {
                Ok(val) => val,
                Err(_) => {
                    write_error(&mut writer, Value::Null, PARSE_ERROR, "Parse error")?;
                    continue;
                }
            };

            let Some(obj) = message.as_object() else {
                write_error(&mut writer, Value::Null, INVALID_REQUEST, "Invalid Request")?;
                continue;
            };

            let has_id = obj.contains_key("id");
            let id = obj.get("id").cloned().unwrap_or(Value::Null);

            let valid_jsonrpc = obj
                .get("jsonrpc")
                .and_then(Value::as_str)
                .is_some_and(|v| v == "2.0");
            let Some(method) = obj.get("method").and_then(Value::as_str) else {
                if has_id {
                    let reply_id = if valid_id(&id) { id } else { Value::Null };
                    write_error(&mut writer, reply_id, INVALID_REQUEST, "Invalid Request")?;
                }
                continue;
            };
            if !valid_jsonrpc || (has_id && !valid_id(&id)) {
                if has_id {
                    let reply_id = if valid_id(&id) { id } else { Value::Null };
                    write_error(&mut writer, reply_id, INVALID_REQUEST, "Invalid Request")?;
                }
                continue;
            }

            let params = obj.get("params").cloned().unwrap_or(Value::Null);

            if method == "exit" {
                return Ok(RunOutcome {
                    clean_exit: self.shutdown_received,
                });
            }

            if has_id {
                self.handle_request(&mut writer, id, method, params)?;
            } else {
                self.handle_notification(&mut writer, method, params)?;
            }
        }

        Ok(RunOutcome { clean_exit: true })
    }

    fn handle_request<W: Write>(
        &mut self,
        writer: &mut W,
        id: Value,
        method: &str,
        params: Value,
    ) -> Result<(), TransportError> {
        if self.shutdown_received {
            return write_error(
                writer,
                id,
                INVALID_REQUEST,
                "Server is shutting down; only `exit` is accepted",
            );
        }

        if !self.initialized && method != "initialize" {
            return write_error(
                writer,
                id,
                SERVER_NOT_INITIALIZED,
                "Server has not been initialized",
            );
        }

        match method {
            "initialize" => {
                if self.initialized {
                    return write_error(writer, id, INVALID_REQUEST, "Already initialized");
                }
                let init_params: InitializeParams = if params.is_null() {
                    InitializeParams::default()
                } else {
                    match serde_json::from_value(params) {
                        Ok(parsed) => parsed,
                        Err(_) => {
                            return write_error(
                                writer,
                                id,
                                INVALID_PARAMS,
                                "Invalid initialize params",
                            );
                        }
                    }
                };
                self.workspace_roots = collect_workspace_roots(&init_params);
                self.initialized = true;
                write_result(
                    writer,
                    id,
                    json!({
                        "capabilities": {
                            "textDocumentSync": {
                                "openClose": true,
                                "change": 1,
                                "save": { "includeText": true }
                            },
                            "hoverProvider": true,
                            "completionProvider": {
                                "triggerCharacters": [":", "/", "\"", "'", "."]
                            },
                            "definitionProvider": true
                        },
                        "serverInfo": {
                            "name": "vaeljs-lsp",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }),
                )
            }
            "shutdown" => {
                self.shutdown_received = true;
                write_result(writer, id, Value::Null)
            }
            "textDocument/hover" => {
                let Ok(pos_params) = serde_json::from_value::<TextDocumentPositionParams>(params)
                else {
                    return write_error(writer, id, INVALID_PARAMS, "Invalid hover params");
                };
                let result = self
                    .documents
                    .get(&pos_params.text_document.uri)
                    .and_then(|doc| {
                        let ctx = DocumentContext {
                            uri: &pos_params.text_document.uri,
                            language_id: &doc.language_id,
                            text: &doc.text,
                            workspace_roots: &self.workspace_roots,
                        };
                        self.backend.hover(&ctx, pos_params.position)
                    });
                let encoded = result
                    .map(serde_json::to_value)
                    .transpose()?
                    .unwrap_or(Value::Null);
                write_result(writer, id, encoded)
            }
            "textDocument/completion" => {
                let Ok(pos_params) = serde_json::from_value::<TextDocumentPositionParams>(params)
                else {
                    return write_error(writer, id, INVALID_PARAMS, "Invalid completion params");
                };
                let list = match self.documents.get(&pos_params.text_document.uri) {
                    Some(doc) => {
                        let ctx = DocumentContext {
                            uri: &pos_params.text_document.uri,
                            language_id: &doc.language_id,
                            text: &doc.text,
                            workspace_roots: &self.workspace_roots,
                        };
                        self.backend.completions(&ctx, pos_params.position)
                    }
                    None => crate::protocol::CompletionList {
                        is_incomplete: false,
                        items: Vec::new(),
                    },
                };
                write_result(writer, id, serde_json::to_value(list)?)
            }
            "textDocument/definition" => {
                let Ok(pos_params) = serde_json::from_value::<TextDocumentPositionParams>(params)
                else {
                    return write_error(writer, id, INVALID_PARAMS, "Invalid definition params");
                };
                let result = self
                    .documents
                    .get(&pos_params.text_document.uri)
                    .and_then(|doc| {
                        let ctx = DocumentContext {
                            uri: &pos_params.text_document.uri,
                            language_id: &doc.language_id,
                            text: &doc.text,
                            workspace_roots: &self.workspace_roots,
                        };
                        self.backend.definition(&ctx, pos_params.position)
                    });
                let encoded = result
                    .map(serde_json::to_value)
                    .transpose()?
                    .unwrap_or(Value::Null);
                write_result(writer, id, encoded)
            }
            _ => write_error(
                writer,
                id,
                METHOD_NOT_FOUND,
                &format!("Method not found: {method}"),
            ),
        }
    }

    fn handle_notification<W: Write>(
        &mut self,
        writer: &mut W,
        method: &str,
        params: Value,
    ) -> Result<(), TransportError> {
        if !self.initialized || self.shutdown_received {
            return Ok(());
        }

        match method {
            "initialized" => Ok(()),
            "textDocument/didOpen" => {
                let Ok(open_params) = serde_json::from_value::<DidOpenTextDocumentParams>(params)
                else {
                    return Ok(());
                };
                let item = open_params.text_document;
                if item.text.len() > MAX_DOCUMENT_BYTES {
                    return Ok(());
                }
                if !self.documents.contains_key(&item.uri)
                    && self.documents.len() >= MAX_OPEN_DOCUMENTS
                {
                    return Ok(());
                }
                let uri = item.uri;
                let doc = OpenDocument {
                    language_id: item.language_id,
                    version: item.version,
                    text: item.text,
                };
                self.documents.insert(uri.clone(), doc);
                self.publish_diagnostics_for(writer, &uri)
            }
            "textDocument/didChange" => {
                let Ok(change_params) =
                    serde_json::from_value::<DidChangeTextDocumentParams>(params)
                else {
                    return Ok(());
                };
                let uri = change_params.text_document.uri;
                let Some(doc) = self.documents.get_mut(&uri) else {
                    return Ok(());
                };
                let mut updated = doc.text.clone();
                for change in &change_params.content_changes {
                    apply_content_change(&mut updated, change);
                    if updated.len() > MAX_DOCUMENT_BYTES {
                        return Ok(());
                    }
                }
                doc.version = change_params.text_document.version;
                doc.text = updated;
                self.publish_diagnostics_for(writer, &uri)
            }
            "textDocument/didSave" => {
                let Ok(save_params) = serde_json::from_value::<DidSaveTextDocumentParams>(params)
                else {
                    return Ok(());
                };
                let uri = save_params.text_document.uri;
                if let Some(new_text) = save_params.text {
                    if new_text.len() > MAX_DOCUMENT_BYTES {
                        return Ok(());
                    }
                    if let Some(doc) = self.documents.get_mut(&uri) {
                        doc.text = new_text;
                    }
                }
                if self.documents.contains_key(&uri) {
                    self.publish_diagnostics_for(writer, &uri)?;
                }
                Ok(())
            }
            "textDocument/didClose" => {
                let Ok(close_params) = serde_json::from_value::<DidCloseTextDocumentParams>(params)
                else {
                    return Ok(());
                };
                let uri = close_params.text_document.uri;
                self.documents.remove(&uri);
                let notification = json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": PublishDiagnosticsParams {
                        uri,
                        version: None,
                        diagnostics: Vec::new(),
                    }
                });
                write_json(writer, &notification)
            }
            _ => Ok(()),
        }
    }

    fn publish_diagnostics_for<W: Write>(
        &self,
        writer: &mut W,
        uri: &str,
    ) -> Result<(), TransportError> {
        let Some(doc) = self.documents.get(uri) else {
            return Ok(());
        };
        let ctx = DocumentContext {
            uri,
            language_id: &doc.language_id,
            text: &doc.text,
            workspace_roots: &self.workspace_roots,
        };
        let diagnostics = self.backend.diagnostics(&ctx);
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": PublishDiagnosticsParams {
                uri: uri.to_owned(),
                version: Some(doc.version),
                diagnostics,
            }
        });
        write_json(writer, &notification)
    }
}

fn collect_workspace_roots(params: &InitializeParams) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(folders) = &params.workspace_folders {
        for folder in folders {
            if let Some(path) = uri_to_file_path(&folder.uri) {
                roots.push(path);
            }
        }
    }
    if let Some(root_uri) = &params.root_uri
        && let Some(path) = uri_to_file_path(root_uri)
        && !roots.contains(&path)
    {
        roots.push(path);
    }
    roots
}

fn valid_id(id: &Value) -> bool {
    matches!(id, Value::Null | Value::Number(_) | Value::String(_))
}

fn write_result<W: Write>(writer: &mut W, id: Value, result: Value) -> Result<(), TransportError> {
    write_json(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
    )
}

fn write_error<W: Write>(
    writer: &mut W,
    id: Value,
    code: i64,
    message: &str,
) -> Result<(), TransportError> {
    write_json(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        }),
    )
}
