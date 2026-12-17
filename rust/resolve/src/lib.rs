//! Unit 4: name and type resolution. From the parser's AST (`groovyls-syntax`) and the class
//! reader (`groovyls-classpath`), computes what Groovy 4.0.26 leaves on the AST at the end of
//! CANONICALIZATION, as far as the Java server's providers read it
//! (research/groovy-resolution.md section 3.2), and checks it against the resolution oracle.

pub mod case;
pub mod diagnostics;
pub mod facts;
pub mod generate;
pub mod java;
pub mod statics;
pub mod types;

use std::collections::HashMap;

use groovyls_classpath::ClassPath;
use groovyls_syntax::ast::Module;
use groovyls_syntax::index::{self, Key};
use serde_json::{Map, Value, json};

/// One source of the compilation unit.
pub struct Source {
    /// Path relative to the workspace root (`src/main/groovy/A.groovy`).
    pub path: String,
    pub text: String,
}

/// The facts of one node, by key, in the oracle's JSON shape.
pub type Facts = Map<String, Value>;

pub struct CompiledFile {
    pub path: String,
    /// `None` when the file was not converted (a syntax error in it or in an earlier file).
    pub module: Option<Module>,
    pub facts: HashMap<Key, Facts>,
}

/// An error the compiler collected.
#[derive(Debug, Clone)]
pub struct CompileError {
    pub kind: &'static str,
    /// Groovy's full message, `... @ line L, column C.` included.
    pub message: String,
    pub span: Option<groovyls_syntax::ast::Span>,
    /// The source the error is in (workspace-relative path), as its `SourceLocator`.
    pub source: String,
    /// Fatal errors are published as Error, the others as Warning.
    pub fatal: bool,
}

impl CompileError {
    /// A syntax error with Groovy's `" @ line L, column C."` suffix.
    pub fn syntax(message: &str, span: groovyls_syntax::ast::Span, fatal: bool) -> Self {
        CompileError {
            kind: "syntax",
            message: format!("{message} @ line {}, column {}.", span.line, span.column),
            span: Some(span),
            source: String::new(),
            fatal,
        }
    }
}

pub struct Compiled {
    pub files: Vec<CompiledFile>,
    pub errors: Vec<CompileError>,
}

/// The order the Java server adds sources to its compilation unit: files found on disk under the
/// workspace first (walk order), then open documents in the iteration order of its
/// `HashMap<URI, String>`. `root_uri` is the workspace root as a `file:` URI with a trailing `/`.
pub fn compile_order(root_uri: &str, disk: &[String], open: &[String]) -> Vec<String> {
    let root_path = root_uri.strip_prefix("file://").unwrap_or(root_uri);
    let hashes: Vec<i32> = open
        .iter()
        .map(|rel| java::file_uri_hash(&format!("{root_path}{}", java::encode_path(rel))))
        .collect();
    let mut out: Vec<String> = disk.to_vec();
    out.extend(
        java::hash_map_order(&hashes, open.len())
            .into_iter()
            .map(|i| open[i].clone()),
    );
    out
}

/// Compiles the sources, in the given order, the way `GroovyServices.compile()` does up to
/// CANONICALIZATION. A syntax error stops the compilation in the CONVERSION phase: files before
/// the broken one keep their converted AST, unresolved; it and the files after it have none.
pub fn compile(sources: &[Source], cp: &ClassPath) -> Compiled {
    let mut modules: Vec<Option<Module>> = Vec::new();
    let mut errors = Vec::new();
    let mut failed = false;
    for s in sources {
        if failed {
            modules.push(None);
            continue;
        }
        let stem = std::path::Path::new(&s.path)
            .file_stem()
            .and_then(|f| f.to_str())
            .unwrap_or_default();
        match groovyls_syntax::parse(&s.text, stem) {
            Ok(p) if p.module.is_some() => {
                // errors AstBuilder collected without stopping: the compile goes on
                errors.extend(p.errors.into_iter().map(|e| CompileError {
                    kind: "syntax",
                    message: e.message,
                    span: Some(groovyls_syntax::ast::Span::new(
                        e.line,
                        e.column,
                        e.last_line,
                        e.last_column,
                    )),
                    source: s.path.clone(),
                    fatal: e.fatal,
                }));
                modules.push(p.module);
            }
            Ok(p) => {
                // Groovy's syntax errors stop the compile in CONVERSION. A file Groovy accepts
                // but tree-sitter cannot lower has neither an AST nor an error (ADR-018).
                for e in p.errors {
                    errors.push(CompileError {
                        kind: "syntax",
                        message: e.message,
                        span: Some(groovyls_syntax::ast::Span::new(
                            e.line,
                            e.column,
                            e.last_line,
                            e.last_column,
                        )),
                        source: s.path.clone(),
                        fatal: e.fatal,
                    });
                }
                modules.push(None);
                failed = true;
            }
            Err(e) => {
                errors.push(CompileError {
                    kind: "exception",
                    message: e,
                    span: None,
                    source: s.path.clone(),
                    fatal: true,
                });
                modules.push(None);
                failed = true;
            }
        }
    }
    let resolved = !failed;
    let mut unit = types::Unit::new(cp);
    for m in modules.iter().flatten() {
        unit.add_module(m);
    }
    if resolved {
        // The members Groovy generates after resolution (inner classes, enums).
        let mut refs: Vec<&mut Module> = modules.iter_mut().flatten().collect();
        generate::run(&mut refs, &unit);
    }
    let mut index = 0;
    let files = sources
        .iter()
        .zip(modules)
        .map(|(s, module)| {
            let mut module = module;
            let facts = match &mut module {
                Some(m) => {
                    let (f, mut e) = facts::facts(m, index, &unit, resolved);
                    for err in e.iter_mut() {
                        err.source = s.path.clone();
                    }
                    index += 1;
                    errors.extend(e);
                    f
                }
                None => HashMap::new(),
            };
            CompiledFile {
                path: s.path.clone(),
                module,
                facts,
            }
        })
        .collect();
    Compiled { files, errors }
}

/// The oracle's JSON for a compiled unit (`oracle/ResolveDump.java`).
pub fn dump(c: &Compiled) -> Value {
    let indexed: Vec<Vec<index::Entry>> = c
        .files
        .iter()
        .map(|f| f.module.as_ref().map(index::index).unwrap_or_default())
        .collect();
    // Groovy's shared nodes (EmptyStatement.INSTANCE, ...) have one entry in the visitor's
    // lookup table for the whole unit: their parent is the one of their last visit, which may be
    // in a later file.
    let mut shared_parent: HashMap<usize, (usize, Option<&'static str>)> = HashMap::new();
    for (fi, entries) in indexed.iter().enumerate() {
        for e in entries.iter().filter(|e| e.key.0 <= index::NULL_CONSTANT) {
            let kind = match e.parent {
                index::Parent::None => None,
                index::Parent::Index(i) => entries.get(i).map(|p| p.kind),
                index::Parent::Synthetic(k) => Some(k),
            };
            shared_parent.insert(e.key.0, (fi, kind));
        }
    }
    let files: Vec<Value> = c
        .files
        .iter()
        .zip(indexed)
        .enumerate()
        .map(|(fi, (f, entries))| {
            // initial values by address, for `initialAddr` (navigation, not in the oracle)
            let mut first: HashMap<usize, usize> = HashMap::new();
            let mut seen: HashMap<Key, usize> = HashMap::new();
            let mut dup: Vec<Option<usize>> = Vec::with_capacity(entries.len());
            for (i, e) in entries.iter().enumerate() {
                first.entry(e.key.0).or_insert(i);
                let f = *seen.entry(e.key).or_insert(i);
                dup.push((f != i).then_some(f));
            }
            let nodes: Vec<Value> = entries
                .into_iter()
                .zip(dup)
                .map(|(e, dup)| {
                    let mut n = Map::new();
                    n.insert("kind".into(), json!(e.kind));
                    n.insert("line".into(), json!(e.span.line));
                    n.insert("column".into(), json!(e.span.column));
                    n.insert("lastLine".into(), json!(e.span.last_line));
                    n.insert("lastColumn".into(), json!(e.span.last_column));
                    let elsewhere = shared_parent
                        .get(&e.key.0)
                        .filter(|(last, _)| e.key.0 <= index::NULL_CONSTANT && *last != fi);
                    n.insert(
                        "parent".into(),
                        match (elsewhere, e.parent) {
                            (Some((_, None)), _) | (None, index::Parent::None) => json!(-1),
                            (Some((_, Some(k))), _) => json!(format!("synthetic {k}")),
                            (None, index::Parent::Index(i)) => json!(i),
                            (None, index::Parent::Synthetic(k)) => json!(format!("synthetic {k}")),
                        },
                    );
                    if let Some(name) = e.name {
                        n.insert("name".into(), json!(name));
                    }
                    // navigation leaves such a module to Java (not in the oracle)
                    if e.kind == "ModuleNode" && f.module.as_ref().is_some_and(|m| m.trailing_dot) {
                        n.insert("unmodelled".into(), json!(true));
                    }
                    // the package node's position (completion, not in the oracle)
                    if e.kind == "ModuleNode"
                        && let Some(m) = f.module.as_ref()
                        && m.package_span.line != -1
                    {
                        let p = m.package_span;
                        n.insert(
                            "packageSpan".into(),
                            json!([p.line, p.column, p.last_line, p.last_column]),
                        );
                        n.insert("package".into(), json!(m.package));
                    }
                    if let Some(facts) = f.facts.get(&e.key) {
                        n.extend(facts.clone());
                    }
                    // the same node visited again (navigation, not in the oracle)
                    if let Some(f) = dup {
                        n.insert("dup".into(), json!(f));
                    }
                    if let Some(addr) = n.remove("initialAddr") {
                        let at = addr.as_u64().and_then(|a| first.get(&(a as usize)));
                        if let Some(i) = at {
                            n.insert("initial".into(), json!(i));
                        } else if !addr.is_null() {
                            // an initial value the visitor did not index
                            n.insert("initial".into(), json!("unindexed"));
                        }
                    }
                    Value::Object(n)
                })
                .collect();
            json!({"file": f.path, "nodes": nodes})
        })
        .collect();
    let errors: Vec<Value> = c
        .errors
        .iter()
        .map(|e| {
            let mut o =
                json!({"kind": e.kind, "message": e.message, "source": e.source, "fatal": e.fatal});
            if let Some(s) = e.span {
                o["line"] = json!(s.line);
                o["column"] = json!(s.column);
                o["lastLine"] = json!(s.last_line);
                o["lastColumn"] = json!(s.last_column);
            }
            o
        })
        .collect();
    let diagnostics: Vec<Value> = diagnostics::diagnostics(c)
        .into_iter()
        .flat_map(|(file, list)| {
            list.into_iter().map(move |d| json!({"file": file, "range": d.range, "severity": d.severity, "message": d.message}))
        })
        .collect();
    json!({"files": files, "errors": errors, "diagnostics": diagnostics})
}
