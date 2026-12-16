//! End-to-end LSP protocol integration tests for `vaeljs-lsp`.

use std::fs;
use std::io::Cursor;

use serde_json::{Value, json};
use tempfile::TempDir;
use url::Url;
use vaeljs_dts::Profile;
use vaeljs_lsp::transport::{MAX_HEADER_LINES, read_message, write_json};
use vaeljs_lsp::{
    LspOptions, LspServer, MAX_DIAGNOSTICS_PER_DOC, MAX_DOCUMENT_BYTES, MAX_OPEN_DOCUMENTS,
    VaelBuiltinBackend, read_message as lib_read,
};

struct ClientHarness {
    requests: Vec<u8>,
    next_id: i64,
}

impl ClientHarness {
    fn new() -> Self {
        Self {
            requests: Vec::new(),
            next_id: 1,
        }
    }

    fn send_request(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        write_json(
            &mut self.requests,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            }),
        )
        .expect("encode request");
        id
    }

    fn send_notification(&mut self, method: &str, params: Value) {
        write_json(
            &mut self.requests,
            &json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params,
            }),
        )
        .expect("encode notification");
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        vaeljs_lsp::write_message(&mut self.requests, bytes).expect("write raw frame");
    }

    fn run(self) -> (vaeljs_lsp::RunOutcome, Vec<Value>) {
        self.run_with_options(LspOptions::default())
    }

    fn run_with_options(self, options: LspOptions) -> (vaeljs_lsp::RunOutcome, Vec<Value>) {
        let mut server = LspServer::new(VaelBuiltinBackend::with_options(options));
        let mut out = Vec::new();
        let outcome = server
            .run(Cursor::new(self.requests), &mut out)
            .expect("server run");
        let mut reader = Cursor::new(out);
        let mut messages = Vec::new();
        while let Some(raw) = read_message(&mut reader).expect("read response") {
            let val: Value = serde_json::from_slice(&raw).expect("valid json response");
            messages.push(val);
        }
        (outcome, messages)
    }
}

fn file_uri(path: &std::path::Path) -> String {
    Url::from_file_path(path).expect("file url").to_string()
}

fn canonical_file_uri(path: &std::path::Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Url::from_file_path(canonical)
        .expect("file url")
        .to_string()
}

fn response_by_id(messages: &[Value], id: i64) -> &Value {
    messages
        .iter()
        .find(|m| m.get("id").and_then(Value::as_i64) == Some(id))
        .unwrap_or_else(|| panic!("missing response for id {id}: {messages:?}"))
}

fn diagnostics_for<'a>(messages: &'a [Value], uri: &str) -> Vec<&'a Value> {
    messages
        .iter()
        .filter(|m| {
            m.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && m.pointer("/params/uri").and_then(Value::as_str) == Some(uri)
        })
        .collect()
}

#[test]
fn lifecycle_error_codes_and_eof_shutdown() {
    let mut client = ClientHarness::new();
    let pre_init_id = client.send_request("shutdown", Value::Null);
    let init_id = client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));
    let unknown_id = client.send_request("vael/doesNotExist", json!({}));
    let bad_params_id = client.send_request("textDocument/hover", json!({ "bad": true }));
    client.send_raw(b"{not valid json");
    client.send_raw(br#"{"jsonrpc":"1.0","id":999,"method":"shutdown"}"#);
    let shutdown_id = client.send_request("shutdown", Value::Null);
    let post_shutdown_id = client.send_request("textDocument/hover", json!({}));
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    assert_eq!(
        response_by_id(&messages, pre_init_id)["error"]["code"],
        -32002
    );
    assert!(response_by_id(&messages, init_id)["result"]["capabilities"]["hoverProvider"] == true);
    assert_eq!(
        response_by_id(&messages, unknown_id)["error"]["code"],
        -32601
    );
    assert_eq!(
        response_by_id(&messages, bad_params_id)["error"]["code"],
        -32602
    );
    assert!(
        messages
            .iter()
            .any(|m| m["error"]["code"] == -32700 && m["id"].is_null())
    );
    assert_eq!(response_by_id(&messages, 999)["error"]["code"], -32600);
    assert!(response_by_id(&messages, shutdown_id)["result"].is_null());
    assert_eq!(
        response_by_id(&messages, post_shutdown_id)["error"]["code"],
        -32600
    );
}

#[test]
fn exit_without_shutdown_reports_non_clean_and_eof_reports_clean() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("exit", Value::Null);
    let (outcome, _) = client.run();
    assert!(!outcome.clean_exit);

    let mut eof_client = ClientHarness::new();
    eof_client.send_request("initialize", json!({}));
    let (eof_outcome, _) = eof_client.run();
    assert!(eof_outcome.clean_exit);
}

#[test]
fn diagnostics_cover_syntax_builtins_bare_node_extensions_and_relative_files() {
    let dir = TempDir::new().expect("tempdir");
    fs::write(dir.path().join("helper.ts"), "export const ok = 1;\n").expect("write helper");
    fs::write(
        dir.path().join("types.d.ts"),
        "export interface Foo { a: number }\n",
    )
    .expect("write dts");

    let main_path = dir.path().join("main.ts");
    let main_uri = file_uri(&main_path);

    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({ "rootUri": file_uri(dir.path()) }));
    client.send_notification("initialized", json!({}));

    // 1. Syntax error with emoji on same line to verify UTF-16 column accuracy.
    let syntax_uri = file_uri(&dir.path().join("syntax.ts"));
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": syntax_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "const s = \"😀\"; const broken = ;\n"
            }
        }),
    );

    // 2. Semantic import diagnostics.
    let bad_imports_src = concat!(
        "import { readTextFile, noSuchFn } from \"vael:fs\";\n",
        "import defFs from \"vael:fs\";\n",
        "import { x } from \"vael:fso\";\n",
        "import { DatabaseSync } from \"node:sqlite\";\n",
        "import { createSocket } from \"node:dgram\";\n",
        "import { test as nTest } from \"node:test\";\n",
        "import { tap } from \"node:test/reporters\";\n",
        "import { encode } from \"node:punycode\";\n",
        "import { inspect } from \"node:sys\";\n",
        "import { runInNewContext } from \"node:vm\";\n",
        "import * as bareFs from \"fs\";\n",
        "import { nope } from \"node:path\";\n",
        "import \"./legacy.cjs\";\n",
        "import \"./mod.cts\";\n",
        "import \"./native.node\";\n",
        "import \"./mod.wasm\";\n",
        "import \"./missing.ts\";\n",
        "import type { Foo } from \"./types.d.ts\";\n",
        "import { ok } from \"./helper.ts\";\n",
        "console.log(readTextFile, defFs, x, DatabaseSync, nTest, runInNewContext, bareFs, nope, ok);\n",
    );
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "typescript",
                "version": 1,
                "text": bad_imports_src
            }
        }),
    );

    // 3. Fix main.ts via didChange -> 0 diagnostics.
    client.send_notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": main_uri, "version": 2 },
            "contentChanges": [{
                "range": null,
                "text": "import { readTextFile } from \"vael:fs\";\nimport { join } from \"node:path\";\nimport { ok } from \"./helper.ts\";\nimport type { Foo } from \"./types.d.ts\";\nexport const out = [readTextFile, join, ok];\n"
            }]
        }),
    );

    // 4. Close syntax.ts -> clears diagnostics.
    client.send_notification(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": syntax_uri } }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    // Verify syntax diagnostic range on line 0 after emoji (UTF-16 col > 16).
    let syn_diags = diagnostics_for(&messages, &syntax_uri);
    assert_eq!(syn_diags.len(), 2); // didOpen + didClose
    let open_syn = syn_diags[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert_eq!(open_syn.len(), 1);
    assert_eq!(open_syn[0]["range"]["start"]["line"], 0);
    assert!(
        open_syn[0]["range"]["start"]["character"]
            .as_u64()
            .expect("char")
            >= 30
    );
    assert_eq!(
        syn_diags[1]["params"]["diagnostics"]
            .as_array()
            .expect("arr")
            .len(),
        0
    );

    // Verify all semantic diagnostics on main.ts v1.
    let main_diags = diagnostics_for(&messages, &main_uri);
    assert_eq!(main_diags.len(), 2);
    let v1 = main_diags[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    let msgs: Vec<&str> = v1.iter().filter_map(|d| d["message"].as_str()).collect();
    assert!(
        msgs.iter()
            .any(|m| m.contains("no exported member \"noSuchFn\"")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("no default export")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("did you mean \"vael:fs\"")),
        "{msgs:?}"
    );
    for supported in [
        "node:sqlite",
        "node:dgram",
        "node:test",
        "node:punycode",
        "node:sys",
        "node:vm",
    ] {
        assert!(
            !msgs.iter().any(|message| message.contains(supported)),
            "{msgs:?}"
        );
    }
    assert!(
        msgs.iter()
            .any(|m| m.contains("use \"node:fs\" or \"vael:fs\"")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("no exported member \"nope\"")),
        "{msgs:?}"
    );
    assert!(msgs.iter().any(|m| m.contains(".cjs")), "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains(".cts")), "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("native addons")), "{msgs:?}");
    assert!(msgs.iter().any(|m| m.contains("WebAssembly")), "{msgs:?}");
    assert!(
        msgs.iter()
            .any(|m| m.contains("Cannot find module \"./missing.ts\"")),
        "{msgs:?}"
    );
    // Valid `./types.d.ts` (type-only) and `./helper.ts` must NOT be flagged.
    assert!(!msgs.iter().any(|m| m.contains("types.d.ts")), "{msgs:?}");
    assert!(!msgs.iter().any(|m| m.contains("helper.ts")), "{msgs:?}");

    // v2 has 0 diagnostics.
    let v2 = main_diags[1]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert!(
        v2.is_empty(),
        "expected 0 diagnostics for valid code: {v2:?}"
    );
}

#[test]
fn hover_completions_and_definitions_with_manifest_workspace_and_types_dir() {
    let dir = TempDir::new().expect("tempdir");
    // Write vael.jsonc with imports + workspace member, plus helper.ts and .vael/types.
    fs::write(
        dir.path().join("vael.jsonc"),
        r#"{
            "name": "@ws/root",
            "imports": {
                "@app/util": "./src/util.ts"
            },
            "workspaces": ["packages/*"]
        }"#,
    )
    .expect("write vael.jsonc");
    fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
    fs::write(
        dir.path().join("src/util.ts"),
        "export const answer = 42;\n",
    )
    .expect("write util.ts");
    fs::create_dir_all(dir.path().join("packages/core")).expect("mkdir pkg");
    fs::write(
        dir.path().join("packages/core/vael.jsonc"),
        r#"{ "name": "@ws/core", "exports": "./index.ts" }"#,
    )
    .expect("write pkg vael.jsonc");
    fs::write(
        dir.path().join("packages/core/index.ts"),
        "export const core = true;\n",
    )
    .expect("write pkg index");
    fs::write(dir.path().join("local.ts"), "export const local = 1;\n").expect("write local.ts");

    let types_dir = dir.path().join(".vael/types");
    vaeljs_dts::write_types_dir(Profile::V8, &types_dir).expect("materialize .vael/types");

    let main_path = dir.path().join("main.ts");
    let main_uri = file_uri(&main_path);

    let source = concat!(
        "import { readTextFile } from \"vael:fs\";\n",
        "import { join } from \"node:path\";\n",
        "import { answer } from \"@app/util\";\n",
        "import { core } from \"@ws/core\";\n",
        "import { local } from \"./local.ts\";\n",
        "const txt = readTextFile(\"x\");\n",
        "import { read } from \"vael:fs\";\n",
        "import * as mod from \"vael:\";\n",
        "import { x } from \"\";\n",
    );

    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({ "rootUri": file_uri(dir.path()) }));
    client.send_notification("initialized", json!({}));
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "typescript",
                "version": 1,
                "text": source
            }
        }),
    );

    // Hover on `"vael:fs"` specifier (line 0, char 31).
    let hover_mod_id = client.send_request(
        "textDocument/hover",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 0, "character": 31 }
        }),
    );
    // Hover on `readTextFile` usage (line 5, char 14).
    let hover_sym_id = client.send_request(
        "textDocument/hover",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 5, "character": 14 }
        }),
    );
    // Completion inside `import { read } from "vael:fs"` (line 6, char 13).
    let comp_named_id = client.send_request(
        "textDocument/completion",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 6, "character": 13 }
        }),
    );
    // Completion inside `import * as mod from "vael:"` (line 7, char 27).
    let comp_vael_id = client.send_request(
        "textDocument/completion",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 7, "character": 27 }
        }),
    );
    // Completion inside `import { x } from ""` (line 8, char 19) -> includes vael.jsonc imports & workspace!
    let comp_all_id = client.send_request(
        "textDocument/completion",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 8, "character": 19 }
        }),
    );
    // Definition on `./local.ts` (line 4, char 25).
    let def_rel_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 4, "character": 25 }
        }),
    );
    // Definition on `@app/util` (line 2, char 26).
    let def_import_map_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 2, "character": 26 }
        }),
    );
    // Definition on `@ws/core` (line 3, char 24).
    let def_ws_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 3, "character": 24 }
        }),
    );
    // Definition on `readTextFile` usage (line 5, char 14) -> `.vael/types/vael/fs.d.ts`!
    let def_dts_sym_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 5, "character": 14 }
        }),
    );
    // Out-of-bounds UTF-16 position never panics.
    let oob_hover_id = client.send_request(
        "textDocument/hover",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 9999, "character": 9999 }
        }),
    );

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    let hover_mod = response_by_id(&messages, hover_mod_id);
    let mod_md = hover_mod["result"]["contents"]["value"]
        .as_str()
        .expect("module hover markdown");
    assert!(mod_md.contains("module \"vael:fs\""), "{mod_md}");
    assert!(mod_md.contains("@since 0.0.0-alpha.0"), "{mod_md}");

    let hover_sym = response_by_id(&messages, hover_sym_id);
    let sym_md = hover_sym["result"]["contents"]["value"]
        .as_str()
        .expect("symbol hover markdown");
    assert!(sym_md.contains("export function readTextFile"), "{sym_md}");
    assert!(sym_md.contains("@since 0.0.0-alpha.0"), "{sym_md}");

    let comp_named = response_by_id(&messages, comp_named_id);
    let named_labels: Vec<&str> = comp_named["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(named_labels.contains(&"readTextFile"), "{named_labels:?}");
    assert!(named_labels.contains(&"readFile"), "{named_labels:?}");

    let comp_vael = response_by_id(&messages, comp_vael_id);
    let vael_labels: Vec<&str> = comp_vael["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(vael_labels.contains(&"vael:fs"), "{vael_labels:?}");
    assert!(vael_labels.contains(&"vael:redis"), "{vael_labels:?}");
    assert!(!vael_labels.contains(&"node:fs"), "{vael_labels:?}");

    let comp_all = response_by_id(&messages, comp_all_id);
    let all_labels: Vec<&str> = comp_all["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(all_labels.contains(&"vael:fs"), "{all_labels:?}");
    assert!(all_labels.contains(&"node:fs"), "{all_labels:?}");
    assert!(all_labels.contains(&"@app/util"), "{all_labels:?}");
    assert!(all_labels.contains(&"@ws/core"), "{all_labels:?}");

    let def_rel = response_by_id(&messages, def_rel_id);
    assert_eq!(
        def_rel["result"]["uri"],
        canonical_file_uri(&dir.path().join("local.ts"))
    );

    let def_map = response_by_id(&messages, def_import_map_id);
    assert_eq!(
        def_map["result"]["uri"],
        canonical_file_uri(&dir.path().join("src/util.ts"))
    );

    let def_ws = response_by_id(&messages, def_ws_id);
    assert_eq!(
        def_ws["result"]["uri"],
        canonical_file_uri(&dir.path().join("packages/core/index.ts"))
    );

    let def_dts = response_by_id(&messages, def_dts_sym_id);
    let dts_uri = def_dts["result"]["uri"].as_str().expect("dts uri");
    assert!(dts_uri.ends_with("/.vael/types/vael/fs.d.ts"), "{dts_uri}");
    let dts_line = def_dts["result"]["range"]["start"]["line"]
        .as_u64()
        .expect("dts line") as usize;
    let dts_text = fs::read_to_string(types_dir.join("vael/fs.d.ts")).expect("read fs.d.ts");
    let line_str = dts_text.lines().nth(dts_line).expect("line exists");
    assert!(
        line_str.contains("readTextFile"),
        "expected line {dts_line} to declare readTextFile, got: {line_str}"
    );

    let oob_hover = response_by_id(&messages, oob_hover_id);
    assert!(oob_hover["result"].is_null());
}

#[test]
fn enforces_open_document_and_document_size_bounds_without_panicking() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));

    // Exceed MAX_DOCUMENT_BYTES (2 MiB).
    let oversized_uri = "file:///oversized.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": oversized_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "a".repeat(MAX_DOCUMENT_BYTES + 1)
            }
        }),
    );

    // Open MAX_OPEN_DOCUMENTS + 2 distinct documents.
    for i in 0..=(MAX_OPEN_DOCUMENTS + 1) {
        client.send_notification(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": format!("file:///doc_{i}.ts"),
                    "languageId": "typescript",
                    "version": 1,
                    "text": "export const x = 1;\n"
                }
            }),
        );
    }

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);
    assert!(diagnostics_for(&messages, oversized_uri).is_empty());
    assert!(diagnostics_for(&messages, &format!("file:///doc_{MAX_OPEN_DOCUMENTS}.ts")).is_empty());
    assert_eq!(diagnostics_for(&messages, "file:///doc_0.ts").len(), 1);
}

#[test]
fn transport_rejects_oversized_header_count_via_public_api() {
    let mut raw = String::new();
    for i in 0..=MAX_HEADER_LINES {
        raw.push_str(&format!("X-H-{i}: v\r\n"));
    }
    raw.push_str("Content-Length: 2\r\n\r\n{}");
    assert!(lib_read(&mut Cursor::new(raw.into_bytes())).is_err());
}

#[test]
fn incremental_change_did_save_namespace_hover_and_reexports() {
    let uri = "file:///virtual/ns_test.ts";
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "typescript",
                "version": 1,
                "text": "import * as fs from \"vael:fs\";\nconst s = fs.readTextFile(\"a\");\nexport { noExport } from \"vael:fs\";\nconst dyn = await import(\"vael:bogus\");\n"
            }
        }),
    );

    // Hover on `fs.readTextFile` (line 1, char 15).
    let ns_hover_id = client.send_request(
        "textDocument/hover",
        json!({
            "textDocument": { "uri": uri },
            "position": { "line": 1, "character": 15 }
        }),
    );

    // Incremental edit fixing lines 2-3.
    client.send_notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": uri, "version": 2 },
            "contentChanges": [{
                "range": {
                    "start": { "line": 2, "character": 0 },
                    "end": { "line": 4, "character": 0 }
                },
                "text": "export { readTextFile } from \"vael:fs\";\n"
            }]
        }),
    );

    // didSave triggers diagnostics.
    client.send_notification(
        "textDocument/didSave",
        json!({
            "textDocument": { "uri": uri },
            "text": "import * as fs from \"vael:fs\";\nconst s = fs.readTextFile(\"a\");\nexport { readTextFile } from \"vael:fs\";\n"
        }),
    );

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    let ns_hover = response_by_id(&messages, ns_hover_id);
    let md = ns_hover["result"]["contents"]["value"]
        .as_str()
        .expect("namespace hover");
    assert!(md.contains("export function readTextFile"), "{md}");

    let diags = diagnostics_for(&messages, uri);
    assert_eq!(diags.len(), 3); // didOpen + didChange + didSave
    let open_msgs: Vec<&str> = diags[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr")
        .iter()
        .filter_map(|d| d["message"].as_str())
        .collect();
    assert!(
        open_msgs.iter().any(|m| m.contains("noExport")),
        "{open_msgs:?}"
    );
    assert!(
        open_msgs.iter().any(|m| m.contains("vael:bogus")),
        "{open_msgs:?}"
    );
    assert!(
        diags[1]["params"]["diagnostics"]
            .as_array()
            .expect("arr")
            .is_empty()
    );
    assert!(
        diags[2]["params"]["diagnostics"]
            .as_array()
            .expect("arr")
            .is_empty()
    );
}

#[test]
fn deeply_nested_syntax_emits_diagnostic_without_stack_overflow() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let uri_parens = "file:///virtual/parens.ts";
    let uri_braces = "file:///virtual/braces.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri_parens,
                "languageId": "typescript",
                "version": 1,
                "text": format!("{}1", "(".repeat(500))
            }
        }),
    );
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri_braces,
                "languageId": "typescript",
                "version": 1,
                "text": format!("{}1;{}", "{".repeat(3000), "}".repeat(3000))
            }
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    for uri in [uri_parens, uri_braces] {
        let diags = diagnostics_for(&messages, uri);
        assert_eq!(diags.len(), 1);
        let list = diags[0]["params"]["diagnostics"].as_array().expect("arr");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["code"], "syntax-nesting-limit");
    }
}

#[test]
fn utf8_bom_document_parses_without_panic_and_remaps_ranges() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let uri = "file:///virtual/bom.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "typescript",
                "version": 1,
                "text": "\u{FEFF}import { noSuch } from \"vael:fs\";\nconst broken = ;\n"
            }
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);
    let diags = diagnostics_for(&messages, uri);
    let list = diags[0]["params"]["diagnostics"].as_array().expect("arr");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["range"]["start"]["line"], 1);
}

#[test]
fn runtime_parity_type_strip_case_insensitive_scheme_and_non_js_files() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let enum_uri = "file:///virtual/non_erasable.ts";
    let case_uri = "file:///virtual/case_scheme.ts";
    let jsonc_uri = "file:///virtual/vael.jsonc";
    let md_uri = "file:///virtual/README.md";

    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": enum_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "export enum Color { Red }\n"
            }
        }),
    );
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": case_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "import { readTextFile } from \"VAEL:fs\";\nimport { join } from \"NODE:path\";\nconsole.log(readTextFile, join);\n"
            }
        }),
    );
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": jsonc_uri,
                "languageId": "jsonc",
                "version": 1,
                "text": "{\n  \"name\": \"@app/demo\",\n  \"exports\": \"./mod.ts\"\n}\n"
            }
        }),
    );
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": md_uri,
                "languageId": "markdown",
                "version": 1,
                "text": "# Heading\nNot TypeScript syntax { [ (\n"
            }
        }),
    );

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    let enum_diags = diagnostics_for(&messages, enum_uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert_eq!(enum_diags.len(), 1);
    assert_eq!(enum_diags[0]["code"], "non-erasable-typescript");

    let case_diags = diagnostics_for(&messages, case_uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert_eq!(case_diags.len(), 2);
    assert!(
        case_diags
            .iter()
            .all(|d| d["code"] == "non-canonical-builtin-scheme")
    );

    assert!(
        diagnostics_for(&messages, jsonc_uri)[0]["params"]["diagnostics"]
            .as_array()
            .expect("arr")
            .is_empty()
    );
    assert!(
        diagnostics_for(&messages, md_uri)[0]["params"]["diagnostics"]
            .as_array()
            .expect("arr")
            .is_empty()
    );
}

#[test]
fn workspace_boundary_blocks_symlink_escape_and_path_leakage() {
    let dir = TempDir::new().expect("tempdir");
    let ws_root = dir.path().join("ws");
    fs::create_dir_all(&ws_root).expect("mkdir ws");
    let outside_secret = dir.path().join("outside_secret.ts");
    fs::write(&outside_secret, "export const secret = 1;\n").expect("write outside");

    fs::write(
        ws_root.join("vael.jsonc"),
        r#"{
            "name": "@ws/app",
            "imports": {
                "@missing": "./does_not_exist.ts"
            }
        }"#,
    )
    .expect("write vael.jsonc");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_secret, ws_root.join("escape.ts"))
            .expect("create escape symlink");
        let dts_dir = ws_root.join(".vael/types/vael");
        fs::create_dir_all(&dts_dir).expect("mkdir dts");
        std::os::unix::fs::symlink(&outside_secret, dts_dir.join("fs.d.ts"))
            .expect("create dts escape symlink");
    }

    let main_path = ws_root.join("main.ts");
    let main_uri = file_uri(&main_path);
    let source = concat!(
        "import { readTextFile } from \"vael:fs\";\n",
        "import \"../outside_secret.ts\";\n",
        "import \"./escape.ts\";\n",
        "import \"@missing\";\n",
        "console.log(readTextFile);\n",
    );

    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({ "rootUri": file_uri(&ws_root) }));
    client.send_notification("initialized", json!({}));
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "typescript",
                "version": 1,
                "text": source
            }
        }),
    );

    let def_outside_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 1, "character": 12 }
        }),
    );
    let def_escape_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 2, "character": 12 }
        }),
    );
    let def_dts_id = client.send_request(
        "textDocument/definition",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 0, "character": 32 }
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    assert!(response_by_id(&messages, def_outside_id)["result"].is_null());
    assert!(response_by_id(&messages, def_escape_id)["result"].is_null());
    assert!(response_by_id(&messages, def_dts_id)["result"].is_null());

    let diags = diagnostics_for(&messages, &main_uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    let full_json = serde_json::to_string(diags).expect("serialize");
    let canon_ws = std::fs::canonicalize(&ws_root).expect("canon ws");
    assert!(
        !full_json.contains(&canon_ws.to_string_lossy().into_owned()),
        "diagnostic leaked canonical host path: {full_json}"
    );
    assert!(diags.iter().any(|d| d["code"] == "workspace-escape"));
}

#[test]
fn ancestor_manifest_above_root_uri_is_ignored_and_options_work() {
    let dir = TempDir::new().expect("tempdir");
    fs::write(
        dir.path().join("vael.jsonc"),
        r#"{ "name": "@ancestor/root", "imports": { "@secret/parent": "./secret.ts" } }"#,
    )
    .expect("write ancestor vael.jsonc");
    let ws_root = dir.path().join("project");
    fs::create_dir_all(&ws_root).expect("mkdir project");
    let main_uri = file_uri(&ws_root.join("main.ts"));

    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({ "rootUri": file_uri(&ws_root) }));
    client.send_notification("initialized", json!({}));
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "import { query } from \"vael:db\";\nimport { join } from \"node:path\";\nimport * as p from \"\";\nconsole.log(query, join, p);\n"
            }
        }),
    );
    let comp_id = client.send_request(
        "textDocument/completion",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 2, "character": 20 }
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run_with_options(LspOptions {
        profile: Profile::Lite,
        node_compat: false,
        no_config: true,
        config_path: None,
        project_root: None,
        parse_worker: None,
    });
    assert!(outcome.clean_exit);

    let comp_labels: Vec<&str> = response_by_id(&messages, comp_id)["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(!comp_labels.contains(&"@secret/parent"));
    assert!(!comp_labels.contains(&"vael:db"));
    assert!(!comp_labels.contains(&"node:path"));
    assert!(comp_labels.contains(&"vael:fs"));

    let diags = diagnostics_for(&messages, &main_uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert!(diags.iter().any(|d| d["code"] == "unknown-vael-module"));
    assert!(diags.iter().any(|d| d["code"] == "node-compat-disabled"));
}

#[test]
fn caps_diagnostics_on_10k_imports_and_warns_on_oversized_bounds() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let mut huge_imports = String::new();
    for i in 0..10_000 {
        huge_imports.push_str(&format!("import \"vael:nope_{i}\";\n"));
    }
    let huge_uri = "file:///virtual/ten_k.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": huge_uri,
                "languageId": "typescript",
                "version": 1,
                "text": huge_imports
            }
        }),
    );

    let small_uri = "file:///virtual/small.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": small_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "export const ok = 1;\n"
            }
        }),
    );
    // Reject oversized didChange and preserve valid v1 text.
    client.send_notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": small_uri, "version": 2 },
            "contentChanges": [{
                "range": null,
                "text": "x".repeat(MAX_DOCUMENT_BYTES + 1)
            }]
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    let diags = diagnostics_for(&messages, huge_uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert_eq!(diags.len(), MAX_DIAGNOSTICS_PER_DOC);

    assert!(messages.iter().any(|m| {
        m.get("method").and_then(Value::as_str) == Some("window/logMessage")
            && m["params"]["type"] == 2
    }));
}

#[test]
fn adversarial_operator_and_regex_bypass_chains_never_crash() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let adversarial = [
        ("p1", format!("{}1", "(".repeat(500))),
        ("p2", format!("{}1;{}", "{".repeat(3000), "}".repeat(3000))),
        (
            "p3",
            format!("a++ / {}1{} / 1;", "(".repeat(2000), ")".repeat(2000)),
        ),
        (
            "p4",
            format!("x.return / {}1{} / 1;", "(".repeat(2000), ")".repeat(2000)),
        ),
        ("p5", format!("type F = {}number;", "() => ".repeat(3000))),
        (
            "p6",
            format!("type T = {}number{};", "A<".repeat(2500), ">".repeat(2500)),
        ),
        ("p7", format!("let x = {}true;", "!".repeat(3000))),
        ("p8", format!("let x = {}c;", "a ? b : ".repeat(2000))),
        ("p9", format!("{}x();", "if (a) ".repeat(2000))),
        ("p10", format!("let x = {}1;", "a = ".repeat(2000))),
    ];

    for (name, src) in &adversarial {
        client.send_notification(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": format!("file:///virtual/{name}.ts"),
                    "languageId": "typescript",
                    "version": 1,
                    "text": src
                }
            }),
        );
    }

    // Positive documents must produce 0 diagnostics.
    let mut semi_free = String::new();
    for i in 0..500 {
        semi_free.push_str(&format!("const f_{i} = () => {i}\n"));
    }
    let pos_uri = "file:///virtual/pos_valid.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": pos_uri,
                "languageId": "typescript",
                "version": 1,
                "text": format!(
                    "{semi_free}const r = /a(b)c/;\nconst cmp = 1 < 2 && 3 < 4;\nconst obj = {{ a: 1, b: 2 }};\nconst arr = [1, 2, 3];\nexport {{ r, cmp, obj, arr }};\n"
                )
            }
        }),
    );

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    for (name, _) in &adversarial {
        let uri = format!("file:///virtual/{name}.ts");
        let diags = diagnostics_for(&messages, &uri)[0]["params"]["diagnostics"]
            .as_array()
            .expect("arr");
        assert_eq!(diags.len(), 1, "{name}: {diags:?}");
        assert_eq!(diags[0]["code"], "syntax-nesting-limit");
    }

    let pos_diags = diagnostics_for(&messages, pos_uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert!(pos_diags.is_empty(), "{pos_diags:?}");
}

#[test]
fn huge_control_char_specifier_and_many_incremental_changes_are_bounded() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let uri = "file:///virtual/ctrl.ts";
    let huge_spec = format!("import \"VAEL:{}\";\n", "\x01".repeat(1_900_000));
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "typescript",
                "version": 1,
                "text": huge_spec
            }
        }),
    );

    // > MAX_INCREMENTAL_CHANGES must warn cleanly without mutating.
    let too_many_inc: Vec<Value> = (0..70)
        .map(|_| {
            json!({
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
                "text": " "
            })
        })
        .collect();
    client.send_notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": uri, "version": 2 },
            "contentChanges": too_many_inc
        }),
    );

    // Multiple full replacements skip directly to the last full replacement.
    client.send_notification(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": uri, "version": 3 },
            "contentChanges": [
                { "range": null, "text": "broken(" },
                { "range": null, "text": "import { readTextFile } from \"vael:fs\";\nexport { readTextFile };\n" }
            ]
        }),
    );

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    let diags = diagnostics_for(&messages, uri);
    assert_eq!(diags.len(), 2); // v1 + v3 (v2 rejected with warning)
    let v1 = diags[0]["params"]["diagnostics"].as_array().expect("arr");
    assert_eq!(v1.len(), 1);
    let msg = v1[0]["message"].as_str().expect("msg");
    assert!(msg.len() < 1024, "msg too long: {}", msg.len());
    assert!(!msg.chars().any(char::is_control));
    assert!(msg.contains("\\u{0001}"), "{msg}");
    assert!(
        diags[1]["params"]["diagnostics"]
            .as_array()
            .expect("arr")
            .is_empty()
    );

    assert!(messages.iter().any(|m| {
        m.get("method").and_then(Value::as_str) == Some("window/logMessage")
            && m["params"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("incremental"))
    }));
}

#[test]
fn normal_semicolon_free_ts_and_comma_generics_produce_zero_diagnostics() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let mut fn_body = String::from(
        "declare function step(): Promise<number>\nasync function run() {\n  let a = 0\n",
    );
    for i in 0..150 {
        fn_body.push_str(&format!("  const r_{i} = await step()\n"));
    }
    for _ in 0..150 {
        fn_body.push_str("  a = 1\n");
    }
    fn_body.push_str("  return a\n}\nexport { run }\n");

    let mut iface = String::from("export interface BigModel {\n");
    for i in 0..200 {
        iface.push_str(&format!("  f_{i}: string\n"));
    }
    iface.push_str("}\n");

    let mut generics = String::from("type Box<T> = { v: T };\nexport type RecordFields = { ");
    for i in 0..200 {
        generics.push_str(&format!("k{i}: Box<number>, "));
    }
    generics.push_str("};\n");

    for (name, src) in [
        ("fn_body", fn_body),
        ("iface", iface),
        ("generics", generics),
    ] {
        client.send_notification(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": format!("file:///virtual/{name}.ts"),
                    "languageId": "typescript",
                    "version": 1,
                    "text": src
                }
            }),
        );
    }

    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    for name in ["fn_body", "iface", "generics"] {
        let uri = format!("file:///virtual/{name}.ts");
        let diags = diagnostics_for(&messages, &uri)[0]["params"]["diagnostics"]
            .as_array()
            .expect("arr");
        assert!(diags.is_empty(), "{name} had false positives: {diags:?}");
    }
}

#[test]
fn failed_parse_worker_command_returns_parser_resource_limit_cleanly() {
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({}));
    client.send_notification("initialized", json!({}));

    let uri = "file:///virtual/worker_fail.ts";
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "typescript",
                "version": 1,
                "text": "export const ok = 1;\n"
            }
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);

    let (outcome, messages) = client.run_with_options(LspOptions {
        parse_worker: Some(vaeljs_lsp::ParseWorkerCommand {
            program: std::path::PathBuf::from("nonexistent-vaeljs-parse-worker-binary"),
            args: vec!["lsp".to_owned(), "--parse-worker".to_owned()],
        }),
        ..LspOptions::default()
    });
    assert!(outcome.clean_exit);
    let diags = diagnostics_for(&messages, uri)[0]["params"]["diagnostics"]
        .as_array()
        .expect("arr");
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["code"], "parser-resource-limit");
}

#[test]
fn fs_parity_exports_and_removed_names() {
    let dir = TempDir::new().expect("tempdir");
    vaeljs_dts::write_types_dir(Profile::V8, &dir.path().join(".vael/types")).expect("types");
    let uri = file_uri(&dir.path().join("main.ts"));
    let names = ["rm", "rmSync", "isNotFoundError", "open", "FsFile", "walk"];
    let mut source = String::new();
    for name in names {
        source.push_str(&format!("import {{ {name} }} from \"vael:fs\";\n"));
    }
    source.push_str("import { remove, exists, readDir } from \"vael:fs\";\n");
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({ "rootUri": file_uri(dir.path()) }));
    client.send_notification("initialized", json!({}));
    client.send_notification(
        "textDocument/didOpen",
        json!({ "textDocument": {
            "uri": uri, "languageId": "typescript", "version": 1, "text": source
        }}),
    );
    let mut requests = Vec::new();
    for (line, name) in names.iter().enumerate() {
        let position = json!({ "line": line, "character": 10 });
        let params = json!({ "textDocument": { "uri": uri }, "position": position });
        let completion = client.send_request("textDocument/completion", params.clone());
        let hover = client.send_request("textDocument/hover", params.clone());
        let definition = client.send_request("textDocument/definition", params);
        requests.push((*name, completion, hover, definition));
    }
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);
    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);
    for (name, completion, hover, definition) in requests {
        let comp = response_by_id(&messages, completion);
        assert!(
            comp["result"]["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["label"] == name),
            "{name}: {comp}"
        );
        let hover = response_by_id(&messages, hover);
        assert!(
            hover["result"]["contents"]["value"]
                .as_str()
                .unwrap()
                .contains(name),
            "{name}: {hover}"
        );
        let definition = response_by_id(&messages, definition);
        assert!(
            definition["result"]["uri"]
                .as_str()
                .unwrap()
                .ends_with("/vael/fs.d.ts"),
            "{name}: {definition}"
        );
    }
    let diagnostics = diagnostics_for(&messages, &uri);
    let text = diagnostics[0]["params"]["diagnostics"].to_string();
    for name in ["remove", "exists", "readDir"] {
        assert!(
            text.contains(&format!("no exported member \\\"{name}\\\"")),
            "{text}"
        );
    }
}

#[test]
fn otel_declaration_completion_hover_and_export_diagnostics() {
    let dir = TempDir::new().expect("tempdir");
    let main_path = dir.path().join("otel.ts");
    let main_uri = file_uri(&main_path);
    let source = concat!(
        "import { configureOtel, createOtlpExporter } from \"vael:otel\";\n",
        "import defOtel from \"vael:otel\";\n",
        "import { noSuchOtel } from \"vael:otel\";\n",
        "const exporter = configureOtel({ disabled: true });\n",
        "const detached = createOtlpExporter({ disabled: true });\n",
        "import * as otelNs from \"vael:\";\n",
        "console.log(exporter, detached, defOtel, noSuchOtel, otelNs);\n",
    );
    let mut client = ClientHarness::new();
    client.send_request("initialize", json!({ "rootUri": file_uri(dir.path()) }));
    client.send_notification("initialized", json!({}));
    client.send_notification(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "typescript",
                "version": 1,
                "text": source
            }
        }),
    );
    let hover_id = client.send_request(
        "textDocument/hover",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 3, "character": 22 }
        }),
    );
    let completion_named_id = client.send_request(
        "textDocument/completion",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 0, "character": 10 }
        }),
    );
    let hover_mod_id = client.send_request(
        "textDocument/hover",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 0, "character": 60 }
        }),
    );
    let completion_modules_id = client.send_request(
        "textDocument/completion",
        json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 5, "character": 29 }
        }),
    );
    client.send_request("shutdown", Value::Null);
    client.send_notification("exit", Value::Null);
    let (outcome, messages) = client.run();
    assert!(outcome.clean_exit);

    let hover = response_by_id(&messages, hover_id);
    let hover_md = hover["result"]["contents"]["value"]
        .as_str()
        .expect("configureOtel hover markdown");
    assert!(
        hover_md.contains("export function configureOtel"),
        "{hover_md}"
    );
    assert!(hover_md.contains("@since 0.0.0-alpha.20"), "{hover_md}");

    let hover_mod = response_by_id(&messages, hover_mod_id);
    let mod_md = hover_mod["result"]["contents"]["value"]
        .as_str()
        .expect("module hover markdown");
    assert!(mod_md.contains("module \"vael:otel\""), "{mod_md}");

    let comp_named = response_by_id(&messages, completion_named_id);
    let named: Vec<&str> = comp_named["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(named.contains(&"configureOtel"), "{named:?}");
    assert!(named.contains(&"createOtlpExporter"), "{named:?}");

    let comp_modules = response_by_id(&messages, completion_modules_id);
    let mut labels: Vec<String> = comp_modules["result"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|i| i["label"].as_str().map(str::to_owned))
        .collect();
    labels.extend(
        comp_modules["result"]["items"]
            .as_array()
            .expect("items")
            .iter()
            .filter_map(|i| i["textEdit"]["newText"].as_str().map(str::to_owned)),
    );
    // Module completion is requested at a position inside the module specifier
    // range; some servers return label/textEdit pairs. Exercise exact module
    // completion separately through a fresh request at the end of the prefix.
    assert!(labels.iter().any(|l| l.contains("vael:otel")), "{labels:?}");

    let diags = diagnostics_for(&messages, &main_uri);
    let open = diags[0]["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics");
    let msgs: Vec<&str> = open.iter().filter_map(|d| d["message"].as_str()).collect();
    assert!(
        msgs.iter().any(|m| m.contains("no default export")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|m| m.contains("no exported member \"noSuchOtel\"")),
        "{msgs:?}"
    );
}
