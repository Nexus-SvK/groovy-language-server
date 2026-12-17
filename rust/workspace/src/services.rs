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
        }
    }

    /// Applies a client message. For the methods answered in Rust, returns the result; `None`
    /// leaves the answer to the Java server.
    pub fn handle(&mut self, message: &Value) -> Option<Value> {
        let method = message.get("method")?.as_str()?;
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
                let first = params["contentChanges"].get(0)?;
                if self.tracker.did_change(doc_uri, first) {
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
                return symbols::workspace_symbols(self.visitor.as_ref(), query);
            }
            m if CONTEXT_REQUESTS.contains(&m) => {
                self.recompile_if_context_changed(doc_uri);
                if m == "textDocument/documentSymbol" {
                    return symbols::document_symbols(self.visitor.as_ref(), doc_uri);
                }
                if m == "textDocument/definition" || m == "textDocument/typeDefinition" {
                    return self.definition(m == "textDocument/typeDefinition", doc_uri, params);
                }
                if m == "textDocument/hover" {
                    return self.hover(doc_uri, params);
                }
                if m == "textDocument/references" {
                    if self.visitor.is_none() {
                        return Some(Value::Array(vec![]));
                    }
                    return self.navigate(doc_uri, params, |nav, line, character| {
                        nav.references(line, character)
                    });
                }
                if m == "textDocument/rename" {
                    if self.visitor.is_none() {
                        return Some(serde_json::json!({"documentChanges": []}));
                    }
                    let new_name = params["newName"].as_str()?;
                    let text_of = |u: &str| self.tracker.text(u).map(str::to_owned);
                    return self.navigate(doc_uri, params, |nav, line, character| {
                        nav.rename(line, character, new_name, &text_of)
                    });
                }
            }
            _ => {}
        }
        None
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

    /// Runs a navigation request; `None` leaves the answer to Java.
    fn navigate(
        &self,
        doc_uri: &str,
        params: &Value,
        ask: impl Fn(&Nav, i64, i64) -> Result<Value, crate::nav::Fallback>,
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
        let nav = Nav::new(visitor, &types, &added, &uri::key(doc_uri));
        match ask(&nav, line, character) {
            Ok(v) => Some(v),
            Err(f) => {
                if std::env::var_os("GROOVYLS_NAV_DEBUG").is_some() {
                    eprintln!("{line}:{character} left to Java at nav.rs:{}", f.0);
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
        let Some(unit) = &self.unit else {
            return;
        };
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
        let nodes = unit.compile(self.root.as_deref(), &self.tracker, cp);
        self.compiled = unit
            .sources
            .iter()
            .zip(nodes)
            .map(|(s, n)| (uri::key(&s.uri), s.uri.clone(), n))
            .collect();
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
