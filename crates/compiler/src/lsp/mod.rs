//! The language server (`ouro lsp`): JSON-RPC over stdio.
//!
//! Full-document sync. On every `didOpen` and `didChange` the whole
//! pipeline (lex, parse, check) reruns on the in-memory text and the
//! diagnostics are published; `didClose` clears them.
//! `textDocument/formatting` returns one whole-document edit with the output
//! of [`crate::format_source`], or no edits when the file has syntax errors.
//! `textDocument/hover` shows the type of the name under the cursor and
//! `textDocument/definition` finds where it is bound (see [`nav`]); both
//! work on files with errors.
//!
//! `textDocument/semanticTokens/full` marks the callee name of every call
//! that can raise with the `raises` modifier on a `function` token, since
//! such a call has no marker in the source.
//!
//! Positions are LSP positions: 0-based lines and UTF-16 code units.
//!
//! The server never stops on bad input: malformed messages get JSON-RPC
//! errors, and a panic inside analysis is caught and logged to stderr.

mod analysis;
mod builtins;
pub mod nav;
pub(crate) mod project;
mod rpc;

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde_json::{json, Value};

pub use analysis::{
    analyze, definition, format, hover, semantic_tokens, to_lsp_diagnostics, LineIndex,
};
use rpc::Message;

/// Run the server on stdin/stdout until `exit`. Returns the process exit
/// code: 0 after `shutdown` then `exit`, 1 otherwise (as the LSP
/// specification asks).
///
/// The compiler entry points the server calls (`check_file`,
/// `format_source`) run on a large stack themselves (see
/// [`crate::driver::stack`]), so the server needs no stack handling of its own.
pub fn run_stdio() -> i32 {
    crate::constructs::macros::run::build_in_background();
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(&mut stdin.lock(), &mut stdout.lock())
}

// JSON-RPC error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const SERVER_NOT_INITIALIZED: i64 = -32002;

struct Server {
    /// Open documents by URI.
    docs: HashMap<String, String>,
    /// URIs diagnostics were last published for, so they can be cleared.
    published: HashSet<String>,
    initialized: bool,
    shutdown: bool,
}

/// Serve requests read from `input`, writing responses and notifications to
/// `output`, until `exit` or end of input. Returns the exit code.
pub fn serve(input: &mut impl BufRead, output: &mut impl Write) -> i32 {
    let mut server = Server {
        docs: HashMap::new(),
        published: HashSet::new(),
        initialized: false,
        shutdown: false,
    };
    loop {
        let msg = match rpc::read(input) {
            Ok(Some(m)) => m,
            // End of input without `exit`.
            Ok(None) => return 1,
            Err(rpc::ReadError::Io) => return 1,
            Err(rpc::ReadError::Json(e)) => {
                let _ = rpc::write(output, &error(Value::Null, PARSE_ERROR, &e));
                continue;
            }
        };
        let Some(msg) = Message::from_json(msg) else {
            let _ = rpc::write(
                output,
                &error(Value::Null, INVALID_REQUEST, "not a JSON-RPC message"),
            );
            continue;
        };
        if let Message::Notification { method, .. } = &msg {
            if method == "exit" {
                return if server.shutdown { 0 } else { 1 };
            }
        }
        let replies = server.handle(msg);
        for reply in replies {
            if rpc::write(output, &reply).is_err() {
                return 1;
            }
        }
    }
}

fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// Run `f`, turning a panic into `None` (logged to stderr).
fn guarded<T>(what: &str, f: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => Some(v),
        Err(e) => {
            let msg = e
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| e.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            eprintln!("ouro lsp: internal error during {what}: {msg}");
            None
        }
    }
}

impl Server {
    fn handle(&mut self, msg: Message) -> Vec<Value> {
        match msg {
            Message::Request { id, method, params } => {
                vec![self.request(id, &method, params)]
            }
            Message::Notification { method, params } => self.notify(&method, params),
            // We send no requests, so ignore any responses.
            Message::Response => Vec::new(),
        }
    }

    fn request(&mut self, id: Value, method: &str, params: Value) -> Value {
        if method == "initialize" {
            self.initialized = true;
            return response(
                id,
                json!({
                    "capabilities": {
                        "positionEncoding": "utf-16",
                        "textDocumentSync": { "openClose": true, "change": 1 },
                        "documentFormattingProvider": true,
                        "hoverProvider": true,
                        "definitionProvider": true,
                        "semanticTokensProvider": {
                            "legend": {
                                "tokenTypes": analysis::TOKEN_TYPES,
                                "tokenModifiers": analysis::TOKEN_MODIFIERS,
                            },
                            "full": true,
                        },
                    },
                    "serverInfo": { "name": "ouro", "version": env!("CARGO_PKG_VERSION") },
                }),
            );
        }
        if !self.initialized {
            return error(id, SERVER_NOT_INITIALIZED, "the server is not initialized");
        }
        if self.shutdown {
            return error(id, INVALID_REQUEST, "the server is shutting down");
        }
        match method {
            "shutdown" => {
                self.shutdown = true;
                response(id, Value::Null)
            }
            "textDocument/formatting" => {
                let Some(uri) = uri_of(&params) else {
                    return error(id, INVALID_PARAMS, "missing textDocument.uri");
                };
                let Some(text) = self.docs.get(uri) else {
                    return response(id, Value::Null);
                };
                match guarded("formatting", || format(text)) {
                    Some(edits) => response(id, edits),
                    None => error(id, INTERNAL_ERROR, "the formatter failed"),
                }
            }
            "textDocument/semanticTokens/full" => {
                let Some(uri) = uri_of(&params) else {
                    return error(id, INVALID_PARAMS, "missing textDocument.uri");
                };
                let Some(text) = self.docs.get(uri) else {
                    return response(id, Value::Null);
                };
                let result = guarded("semantic tokens", || {
                    let checked =
                        crate::driver::stack::with_large_stack(|| project::check(&self.docs, uri));
                    match checked {
                        Some(c) => {
                            crate::driver::stack::with_large_stack(|| c.semantic_tokens(uri))
                        }
                        None => semantic_tokens(text),
                    }
                });
                match result {
                    Some(v) => response(id, v),
                    None => error(id, INTERNAL_ERROR, "the language server failed"),
                }
            }
            "textDocument/hover" | "textDocument/definition" => {
                let Some(uri) = uri_of(&params) else {
                    return error(id, INVALID_PARAMS, "missing textDocument.uri");
                };
                let position = &params["position"];
                if !position.is_object() {
                    return error(id, INVALID_PARAMS, "missing position");
                }
                let Some(text) = self.docs.get(uri) else {
                    return response(id, Value::Null);
                };
                let is_hover = method == "textDocument/hover";
                let result = guarded("hover or go-to-definition", || {
                    // A file in a project is analysed with the rest of it, so
                    // imported names resolve; anything else on its own.
                    let checked =
                        crate::driver::stack::with_large_stack(|| project::check(&self.docs, uri));
                    match checked {
                        Some(c) => crate::driver::stack::with_large_stack(|| {
                            if is_hover {
                                c.hover(uri, position)
                            } else {
                                c.definition(uri, position)
                            }
                        }),
                        None if is_hover => hover(text, position),
                        None => definition(uri, text, position),
                    }
                });
                match result {
                    Some(v) => response(id, v),
                    None => error(id, INTERNAL_ERROR, "the language server failed"),
                }
            }
            _ => error(id, METHOD_NOT_FOUND, &format!("unknown method `{method}`")),
        }
    }

    fn notify(&mut self, method: &str, params: Value) -> Vec<Value> {
        if !self.initialized || self.shutdown {
            return Vec::new();
        }
        match method {
            "textDocument/didOpen" => {
                let doc = &params["textDocument"];
                let (Some(uri), Some(text)) = (doc["uri"].as_str(), doc["text"].as_str()) else {
                    return Vec::new();
                };
                self.docs.insert(uri.to_string(), text.to_string());
                self.publish(uri)
            }
            "textDocument/didChange" => {
                let Some(uri) = uri_of(&params) else {
                    return Vec::new();
                };
                // Full sync: the last change holds the whole text.
                let text = params["contentChanges"]
                    .as_array()
                    .and_then(|c| c.last())
                    .and_then(|c| c["text"].as_str());
                let Some(text) = text else {
                    return Vec::new();
                };
                self.docs.insert(uri.to_string(), text.to_string());
                self.publish(uri)
            }
            "textDocument/didClose" => {
                let Some(uri) = uri_of(&params) else {
                    return Vec::new();
                };
                self.docs.remove(uri);
                vec![publish_diagnostics(uri, Vec::new())]
            }
            _ => Vec::new(),
        }
    }

    /// Check the project containing `uri` and publish diagnostics for each
    /// of its files that is open or has any, and clear files that had some
    /// before.
    fn publish(&mut self, uri: &str) -> Vec<Value> {
        let checked = guarded("checking", || {
            crate::driver::stack::with_large_stack(|| project::check(&self.docs, uri))
        });
        let by_uri = match checked {
            Some(Some(c)) => guarded("diagnostics", || c.diagnostics()).unwrap_or_default(),
            Some(None) => {
                let text = &self.docs[uri];
                let diags = guarded("checking", || analyze(uri, text)).unwrap_or_default();
                HashMap::from([(uri.to_string(), diags)])
            }
            None => HashMap::new(),
        };
        let mut out = Vec::new();
        let mut now = HashSet::new();
        let mut uris: Vec<_> = by_uri.keys().cloned().collect();
        uris.sort();
        for u in uris {
            let diags = &by_uri[&u];
            if self.docs.contains_key(&u) || !diags.is_empty() {
                out.push(publish_diagnostics(&u, diags.clone()));
                if diags.is_empty() {
                    self.published.remove(&u);
                } else {
                    now.insert(u);
                }
            }
        }
        // Files of this project that had diagnostics and are now clean.
        let mut stale: Vec<_> = self
            .published
            .iter()
            .filter(|u| by_uri.contains_key(*u) && !now.contains(*u) && !self.docs.contains_key(*u))
            .cloned()
            .collect();
        stale.sort();
        for u in stale {
            out.push(publish_diagnostics(&u, Vec::new()));
            self.published.remove(&u);
        }
        self.published.extend(now);
        out
    }
}

fn uri_of(params: &Value) -> Option<&str> {
    params["textDocument"]["uri"].as_str()
}

fn publish_diagnostics(uri: &str, diagnostics: Vec<Value>) -> Value {
    notification(
        "textDocument/publishDiagnostics",
        json!({ "uri": uri, "diagnostics": diagnostics }),
    )
}
