//! `GroovyServices`: what each client message does to the server's state, and the answers of
//! the methods ported to Rust.

use std::path::{Path, PathBuf};

use groovyls_classpath::{ClassPath, Jdk};
use serde_json::Value;

use crate::nav::Nav;
use crate::symbols;
use crate::tracker::Tracker;
use crate::unit::Unit;
use crate::uri;
use crate::visitor::Visitor;

/// Requests that recompile when their document is not the last one compiled
/// (`recompileIfContextChanged`).
const CONTEXT_REQUESTS: [&str; 8] = [
    "textDocument/hover",
    "textDocument/completion",
    "textDocument/definition",
    "textDocument/signatureHelp",
    "textDocument/typeDefinition",
    "textDocument/references",
    "textDocument/rename",
    "textDocument/documentSymbol",
];

/// What the server answers a client message with.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The result of a language-feature request.
    Answer(Value),
    /// Where the Java server throws, or a case the state does not model (`nav::Unanswered`):
    /// an internal error.
    Failed,
    /// Not a language-feature request: a notification, the lifecycle, or an unknown method.
    NotMine,
}

impl From<Option<Value>> for Reply {
    fn from(answer: Option<Value>) -> Reply {
        answer.map_or(Reply::Failed, Reply::Answer)
    }
}

pub struct Services {
    root: Option<PathBuf>,
    tracker: Tracker,
    /// The factory's compilation unit; `None` before it is created and after a classpath change.
    unit: Option<Unit>,
    /// Each source's node index from the last compile, in source order: (key, URI, nodes).
    compiled: Vec<(String, String, Vec<Value>)>,
    visitor: Option<Visitor>,
    previous_context: Option<String>,
    /// `additionalClasspathList` (`null` until the first configuration).
    classpath: Option<Vec<String>>,
    jdk: Option<Jdk>,
    cp: Option<(Vec<PathBuf>, ClassPath)>,
    /// `prevDiagnosticsByFile`: the URIs that had diagnostics after the last compile.
    previous_diagnostics: Option<Vec<String>>,
    /// The notifications the Java server would have sent so far (publishDiagnostics), for a
    /// front door that runs without it.
    outbox: Vec<Value>,
    /// The ClassGraph scan of the class path, built on first use for it.
    index: std::cell::RefCell<Option<(Vec<PathBuf>, std::rc::Rc<groovyls_classpath::ClassIndex>)>>,
}

impl Services {
    pub fn new(jdk: Option<Jdk>) -> Self {
        Services {
            root: None,
            tracker: Tracker::default(),
            unit: None,
            compiled: Vec::new(),
            visitor: None,
            previous_context: None,
            classpath: None,
            jdk,
            cp: None,
            previous_diagnostics: None,
            outbox: Vec::new(),
            index: std::cell::RefCell::new(None),
        }
    }

    /// Applies a client message and answers the language-feature requests.
    pub fn handle(&mut self, message: &Value) -> Reply {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Reply::NotMine;
        };
        let params = &message["params"];
        let doc_uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "initialize" => {
                if let Some(root) = params["rootUri"].as_str().and_then(uri::path_of) {
                    self.root = Some(root);
                    self.create_or_update();
                }
            }
            "textDocument/didOpen" => {
                let text = params["textDocument"]["text"].as_str().unwrap_or_default();
                self.tracker.did_open(doc_uri, text);
                self.compile_and_visit(doc_uri);
            }
            "textDocument/didChange" => {
                if let Some(first) = params["contentChanges"].get(0)
                    && self.tracker.did_change(doc_uri, first)
                {
                    self.compile_and_visit(doc_uri);
                }
            }
            "textDocument/didClose" => {
                self.tracker.did_close(doc_uri);
                self.compile_and_visit(doc_uri);
            }
            "workspace/didChangeWatchedFiles" => {
                let same = self.create_or_update();
                let keys: Vec<String> = params["changes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["uri"].as_str().map(uri::key))
                    .collect();
                self.compile();
                if same {
                    self.visit_some(&keys);
                } else {
                    self.visit_all();
                }
            }
            "workspace/didChangeConfiguration" => self.configure(&params["settings"]),
            "workspace/symbol" => {
                let query = params["query"].as_str().unwrap_or_default();
                return symbols::workspace_symbols(self.visitor.as_ref(), query).into();
            }
            m if CONTEXT_REQUESTS.contains(&m) => {
                self.recompile_if_context_changed(doc_uri);
                if m == "textDocument/signatureHelp" || m == "textDocument/completion" {
                    return self.with_placeholder(m, doc_uri, params).into();
                }
                if m == "textDocument/documentSymbol" {
                    return symbols::document_symbols(self.visitor.as_ref(), doc_uri).into();
                }
                if m == "textDocument/definition" || m == "textDocument/typeDefinition" {
                    return self
                        .definition(m == "textDocument/typeDefinition", doc_uri, params)
                        .into();
                }
                if m == "textDocument/hover" {
                    return self.hover(doc_uri, params).into();
                }
                if m == "textDocument/references" {
                    if self.visitor.is_none() {
                        return Reply::Answer(Value::Array(vec![]));
                    }
                    return self
                        .navigate(doc_uri, params, |nav, line, character| {
                            nav.references(line, character)
                        })
                        .into();
                }
                if m == "textDocument/rename" {
                    if self.visitor.is_none() {
                        return Reply::Answer(serde_json::json!({"documentChanges": []}));
                    }
                    let Some(new_name) = params["newName"].as_str() else {
                        return Reply::Failed;
                    };
                    let text_of = |u: &str| self.tracker.text(u).map(str::to_owned);
                    return self
                        .navigate(doc_uri, params, |nav, line, character| {
                            nav.rename(line, character, new_name, &text_of)
                        })
                        .into();
                }
            }
            _ => {}
        }
        Reply::NotMine
    }

    /// Completion and signature help: with no node at the position, the Java server edits the
    /// document through `didChange` (a placeholder name, or a `)`), compiles, answers, and puts
    /// the text back with another `didChange` and compile. An edit that throws changes nothing
    /// and is not undone.
    fn with_placeholder(&mut self, method: &str, doc_uri: &str, params: &Value) -> Option<Value> {
        let line = params["position"]["line"].as_i64()?;
        let character = params["position"]["character"].as_i64()?;
        // with no visitor yet, getNodeAtLineAndColumn throws
        let visitor = self.visitor.as_ref()?;
        let mut original = None;
        if !crate::nav::has_node_at(visitor, &uri::key(doc_uri), line, character) {
            let text = self.tracker.text(doc_uri).map(str::to_owned);
            let insert = match (method, &text) {
                ("textDocument/signatureHelp", _) => Some(")"),
                (_, None) => None,
                (_, Some(text)) => {
                    let offset = crate::tracker::offset(text, line, character);
                    if offset < 0 {
                        // getOffset never returns past the last line (ADR-011): Java hangs
                        return None;
                    }
                    let units: Vec<u16> = text.encode_utf16().collect();
                    let start = offset - character;
                    if start < 0 || offset as usize > units.len() {
                        None
                    } else {
                        let before =
                            String::from_utf16_lossy(&units[start as usize..offset as usize]);
                        Some(if constructor_call_prefix(&before) {
                            "a()"
                        } else {
                            "a"
                        })
                    }
                }
            };
            if let (Some(insert), Some(text)) = (insert, text) {
                let at = serde_json::json!({"line": line, "character": character});
                let change = serde_json::json!({"range": {"start": at, "end": at}, "text": insert});
                if self.tracker.did_change(doc_uri, &change) {
                    self.compile_and_visit(doc_uri);
                    original = Some(text);
                }
            }
        }
        let answer = if method == "textDocument/signatureHelp" {
            self.signature_help(doc_uri, params)
        } else {
            self.completion(doc_uri, params)
        };
        if let Some(text) = original {
            let change = serde_json::json!({"text": text});
            if self.tracker.did_change(doc_uri, &change) {
                self.compile_and_visit(doc_uri);
            }
        }
        answer
    }

    /// `CompletionProvider`, with the class index of the current class path.
    fn completion(&self, doc_uri: &str, params: &Value) -> Option<Value> {
        let (entries, cp) = self.cp.as_ref()?;
        let fresh = self
            .index
            .borrow()
            .as_ref()
            .is_none_or(|(e, _)| e != entries);
        if fresh {
            let index = groovyls_classpath::ClassIndex::build(cp).ok()?;
            *self.index.borrow_mut() = Some((entries.clone(), std::rc::Rc::new(index)));
        }
        let index = self.index.borrow().as_ref().map(|(_, i)| i.clone());
        self.navigate(doc_uri, params, |nav, line, character| {
            nav.completion(line, character, index.as_deref())
        })
    }

    /// `SignatureHelpProvider`.
    fn signature_help(&self, doc_uri: &str, params: &Value) -> Option<Value> {
        self.navigate(doc_uri, params, |nav, line, character| {
            nav.signature_help(line, character)
        })
    }

    /// `DefinitionProvider` / `TypeDefinitionProvider`.
    fn definition(&self, type_definition: bool, doc_uri: &str, params: &Value) -> Option<Value> {
        if self.visitor.is_none() {
            return Some(Value::Array(vec![]));
        }
        self.navigate(doc_uri, params, |nav, line, character| {
            nav.definition(type_definition, doc_uri, line, character)
        })
    }

    /// `HoverProvider`.
    fn hover(&self, doc_uri: &str, params: &Value) -> Option<Value> {
        if self.visitor.is_none() {
            return Some(Value::Null);
        }
        self.navigate(doc_uri, params, |nav, line, character| {
            nav.hover(line, character)
        })
    }

    /// Runs a navigation request; `None` where the Java server throws, or where the state cannot
    /// tell its answer (`nav::Unanswered`).
    fn navigate(
        &self,
        doc_uri: &str,
        params: &Value,
        ask: impl Fn(&Nav, i64, i64) -> Result<Value, crate::nav::Unanswered>,
    ) -> Option<Value> {
        let visitor = self.visitor.as_ref()?;
        let (_, cp) = self.cp.as_ref()?;
        let line = params["position"]["line"].as_i64()?;
        let character = params["position"]["character"].as_i64()?;
        let types = groovyls_resolve::types::Unit::new(cp);
        let added = self
            .unit
            .as_ref()
            .map(|u| u.added.clone())
            .unwrap_or_default();
        let linked = crate::nav::linked(visitor, &self.compiled);
        let nav = Nav::new(visitor, &types, &added, &uri::key(doc_uri), linked);
        match ask(&nav, line, character) {
            Ok(v) => Some(v),
            Err(f) => {
                if std::env::var_os("GROOVYLS_NAV_DEBUG").is_some() {
                    eprintln!("{line}:{character} unanswered at nav.rs:{}", f.0);
                }
                None
            }
        }
    }

    fn configure(&mut self, settings: &Value) {
        if !settings.is_object() {
            return;
        }
        let list: Vec<String> = settings["groovy"]["classpath"]
            .as_array()
            .filter(|_| settings["groovy"].is_object())
            .into_iter()
            .flatten()
            .map(|e| match e {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect();
        if self.classpath.as_ref() == Some(&list) {
            return;
        }
        self.classpath = Some(list);
        self.unit = None;
        self.create_or_update();
        self.compile();
        self.visit_all();
        self.previous_context = None;
    }

    /// `createOrUpdateCompilationUnit`: whether the unit is the same one as before.
    fn create_or_update(&mut self) -> bool {
        let same = self.unit.is_some();
        let changed = same.then(|| self.tracker.changed().clone());
        let unit = self.unit.get_or_insert_with(Unit::default);
        unit.update(self.root.as_deref(), &self.tracker, changed.as_ref());
        self.tracker.reset_changed();
        same
    }

    fn compile_and_visit(&mut self, u: &str) {
        let same = self.create_or_update();
        self.compile();
        if same {
            self.visit_some(&[uri::key(u)]);
        } else {
            self.visit_all();
        }
        self.previous_context = Some(uri::key(u));
    }

    fn recompile_if_context_changed(&mut self, u: &str) {
        let k = uri::key(u);
        match &self.previous_context {
            None => return,
            Some(p) if *p == k => return,
            _ => {}
        }
        self.tracker.force_changed(u);
        self.compile_and_visit(u);
    }

    /// `getClasspathList`: jars, and the jars directly in listed folders (`dir` or `dir/*`).
    fn classpath_entries(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for entry in self.classpath.iter().flatten() {
            let (entry, must_be_dir) = match entry.strip_suffix('*') {
                Some(e) => (e, true),
                None => (entry.as_str(), false),
            };
            let p = Path::new(entry);
            if p.is_dir() {
                if let Ok(rd) = std::fs::read_dir(p) {
                    for c in rd.flatten() {
                        let cp = c.path();
                        if cp.is_file() && c.file_name().to_string_lossy().ends_with(".jar") {
                            out.push(cp);
                        }
                    }
                }
            } else if !must_be_dir && p.is_file() && entry.ends_with(".jar") {
                out.push(p.to_path_buf());
            }
        }
        out
    }

    fn compile(&mut self) {
        if self.unit.is_none() {
            return;
        }
        let entries = self.classpath_entries();
        if self.cp.as_ref().is_none_or(|(e, _)| *e != entries) {
            match ClassPath::open(self.jdk.clone(), &entries) {
                Ok((cp, _)) => self.cp = Some((entries, cp)),
                Err(_) => return,
            }
        }
        let Some((_, cp)) = &self.cp else {
            return;
        };
        let Some(unit) = self.unit.as_mut() else {
            return;
        };
        let (nodes, diagnostics) = unit.compile(self.root.as_deref(), &self.tracker, cp);
        self.compiled = unit
            .sources
            .iter()
            .zip(nodes)
            .map(|(s, n)| (uri::key(&s.uri), s.uri.clone(), n))
            .collect();
        self.publish(diagnostics);
    }

    /// `handleErrorCollector`: the files with diagnostics, and an empty list for each file that
    /// had some after the previous compile.
    fn publish(&mut self, diagnostics: Vec<(String, Vec<Value>)>) {
        let by_uri: Vec<(String, Vec<Value>)> = diagnostics
            .into_iter()
            .map(|(name, list)| (path_uri(&name), list))
            .collect();
        for (u, list) in &by_uri {
            self.outbox.push(publish_params(u, list.clone()));
        }
        if let Some(previous) = self.previous_diagnostics.take() {
            for u in previous {
                if !by_uri.iter().any(|(x, _)| *x == u) {
                    self.outbox.push(publish_params(&u, vec![]));
                }
            }
        }
        self.previous_diagnostics = Some(by_uri.into_iter().map(|(u, _)| u).collect());
    }

    /// The notifications queued since the last call.
    pub fn take_notifications(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outbox)
    }

    fn added(&self, key: &str) -> u64 {
        self.unit
            .as_ref()
            .and_then(|u| u.added.get(key).copied())
            .unwrap_or(0)
    }

    fn visit_all(&mut self) {
        if self.unit.is_none() {
            return;
        }
        let mut v = Visitor::default();
        for (k, u, n) in &self.compiled {
            v.put(k.clone(), u.clone(), n, self.added(k));
        }
        self.visitor = Some(v);
    }

    fn visit_some(&mut self, keys: &[String]) {
        if self.visitor.is_none() {
            self.visit_all();
            return;
        }
        if self.unit.is_none() {
            return;
        }
        let added: Vec<u64> = self
            .compiled
            .iter()
            .map(|(k, _, _)| self.added(k))
            .collect();
        let Some(v) = self.visitor.as_mut() else {
            return;
        };
        for k in keys {
            v.remove(k);
        }
        for ((k, u, n), a) in self.compiled.iter().zip(added) {
            if keys.contains(k) {
                v.put(k.clone(), u.clone(), n, a);
            }
        }
    }
}

/// `PATTERN_CONSTRUCTOR_CALL` (`.*new \\w*$`) matching the whole line before the position:
/// `.` takes no line terminator, `\\w` is ASCII.
fn constructor_call_prefix(before: &str) -> bool {
    if before
        .chars()
        .any(|c| matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}'))
    {
        return false;
    }
    before
        .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_')
        .ends_with("new ")
}

/// `Paths.get(name).toUri().toString()`.
fn path_uri(name: &str) -> String {
    format!("file://{}", groovyls_resolve::java::encode_path(name))
}

fn publish_params(uri: &str, diagnostics: Vec<Value>) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {"diagnostics": diagnostics, "uri": uri},
    })
}

#[cfg(test)]
mod tests {
    use super::constructor_call_prefix;

    #[test]
    fn constructor_call_prefix_is_java_s_pattern() {
        assert!(constructor_call_prefix("    def x = new Fo"));
        assert!(constructor_call_prefix("new "));
        assert!(!constructor_call_prefix("    def x = renew"));
        assert!(!constructor_call_prefix("new Foo."));
    }
}
