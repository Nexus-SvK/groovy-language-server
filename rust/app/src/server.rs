//! The server loop: every client message goes to the state mirror (`groovyls-workspace`), which
//! answers what the Java server answered (ADR-019 to ADR-025).
//!
//! - `initialize`: the Java server's capabilities, fixed.
//! - `shutdown`: `{}` (`new Object()`); `exit`: the process ends with status 0.
//! - The requests the server implements: the mirror's answers.
//! - Notifications: the publishDiagnostics of each compile, before the next response.
//! - A request lsp4j knows but the server does not implement: lsp4j's default throws
//!   `UnsupportedOperationException`, an internal error. A `$/` request: `null`. Any other request:
//!   "Unsupported request method". Unknown notifications are dropped.

use std::io::{self, BufReader, Write};
use std::process::ExitCode;

use groovyls_workspace::Services;
use serde_json::{Value, json};

use crate::frame;

/// The requests lsp4j's service interfaces declare (`ServiceEndpoints.getSupportedMethods` of
/// the server, on lsp4j as bundled): a request among them the server does not implement throws.
const LSP_REQUESTS: &[&str] = &[
    "callHierarchy/incomingCalls",
    "callHierarchy/outgoingCalls",
    "codeAction/resolve",
    "codeLens/resolve",
    "completionItem/resolve",
    "documentLink/resolve",
    "textDocument/codeAction",
    "textDocument/codeLens",
    "textDocument/colorPresentation",
    "textDocument/declaration",
    "textDocument/documentColor",
    "textDocument/documentHighlight",
    "textDocument/documentLink",
    "textDocument/foldingRange",
    "textDocument/formatting",
    "textDocument/implementation",
    "textDocument/linkedEditingRange",
    "textDocument/moniker",
    "textDocument/onTypeFormatting",
    "textDocument/prepareCallHierarchy",
    "textDocument/prepareRename",
    "textDocument/rangeFormatting",
    "textDocument/selectionRange",
    "textDocument/semanticTokens/full",
    "textDocument/semanticTokens/full/delta",
    "textDocument/semanticTokens/range",
    "textDocument/typeHierarchy",
    "textDocument/willSaveWaitUntil",
    "typeHierarchy/resolve",
    "workspace/executeCommand",
    "workspace/willCreateFiles",
    "workspace/willDeleteFiles",
    "workspace/willRenameFiles",
];

/// The capabilities `GroovyLanguageServer.initialize` returns.
fn capabilities() -> Value {
    json!({"capabilities": {
        "completionProvider": {"resolveProvider": false, "triggerCharacters": ["."]},
        "definitionProvider": true,
        "documentSymbolProvider": true,
        "hoverProvider": true,
        "referencesProvider": true,
        "renameProvider": true,
        "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
        "textDocumentSync": 1,
        "typeDefinitionProvider": true,
        "workspaceSymbolProvider": true,
    }})
}

fn write(out: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    out.flush()
}

/// The answer to a request, from the mirror's answer (if it has one).
pub fn answer(method: &str, id: &Value, mirrored: Option<Value>) -> Value {
    let result = |r: Value| json!({"jsonrpc": "2.0", "id": id, "result": r});
    let error = |code: i64, message: String| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    match method {
        "initialize" => result(capabilities()),
        "shutdown" => result(json!({})),
        _ if mirrored.is_some() => result(mirrored.unwrap_or(Value::Null)),
        m if m.starts_with("$/") => result(Value::Null),
        // Java's reply carries its stack trace as `data`, which Rust does not have (ADR-025)
        m if LSP_REQUESTS.contains(&m) => error(-32603, "Internal error.".into()),
        // a ported method the mirror leaves to Java, where Java throws (a reference to an import,
        // ADR-022): the same internal error
        "textDocument/documentSymbol"
        | "workspace/symbol"
        | "textDocument/definition"
        | "textDocument/typeDefinition"
        | "textDocument/hover"
        | "textDocument/references"
        | "textDocument/rename"
        | "textDocument/signatureHelp"
        | "textDocument/completion" => error(-32603, "Internal error.".into()),
        m => error(-32601, format!("Unsupported request method: {m}")),
    }
}

/// Serves the LSP on stdin and stdout until `exit` or the end of input.
pub fn run(jdk: Option<groovyls_classpath::Jdk>) -> Result<ExitCode, String> {
    let mut services = Services::new(jdk);
    let mut stdin = BufReader::new(io::stdin().lock());
    let mut out = io::stdout().lock();
    while let Some(f) =
        frame::read(&mut stdin).map_err(|e| format!("reading from the client failed: {e}"))?
    {
        let message: Value = serde_json::from_slice(&f.body).unwrap_or(Value::Null);
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mirrored = services.handle(&message);
        for n in services.take_notifications() {
            write(&mut out, &n).map_err(|e| e.to_string())?;
        }
        if method == "exit" {
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(id) = message.get("id").filter(|_| !method.is_empty()) {
            write(&mut out, &answer(&method, id, mirrored)).map_err(|e| e.to_string())?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
