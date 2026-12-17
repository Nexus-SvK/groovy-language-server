//! The Java server's compilation unit (`CompilationUnitFactory`, `GroovyLSCompilationUnit`): one
//! unit for the session, whose sources are kept in insertion order; a changed source is removed
//! and added again at the end. Compiling gives each source's AST node index (as the resolution
//! oracle prints it), or none when Groovy built no AST for it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use groovyls_classpath::ClassPath;
use groovyls_resolve::{Source, compile, dump};
use serde_json::Value;

use crate::tracker::Tracker;
use crate::uri;

#[derive(Debug, Clone)]
pub enum Origin {
    /// Read from disk at each compile (`addSource(File)`).
    Disk(PathBuf),
    /// An open document; the URI as the client sent it.
    Open(String),
}

#[derive(Debug, Clone)]
pub struct SourceEntry {
    /// `SourceUnit.getName()`: the file path.
    pub name: String,
    /// `getSource().getURI().toString()`.
    pub uri: String,
    pub origin: Origin,
}

#[derive(Debug, Default)]
pub struct Unit {
    pub sources: Vec<SourceEntry>,
    /// When each source (by URI key) was last added as a new `SourceUnit`: Groovy parses and
    /// resolves only those again; the other modules are kept, with the class nodes they resolved
    /// against at that time.
    pub added: HashMap<String, u64>,
    updates: u64,
}

impl Unit {
    /// `CompilationUnit.addSource`: a source with the same name is replaced in place.
    fn add(&mut self, e: SourceEntry) {
        self.added.insert(uri::key(&e.uri), self.updates);
        match self.sources.iter_mut().find(|s| s.name == e.name) {
            Some(s) => *s = e,
            None => self.sources.push(e),
        }
    }

    /// `removeSources` of the sources whose URI changed.
    fn remove_changed(&mut self, changed: &HashSet<String>) {
        self.sources
            .retain(|s| !changed.contains(&uri::key(&s.uri)));
    }

    /// `CompilationUnitFactory.create` on this unit; `changed` is `None` for a new unit.
    pub fn update(
        &mut self,
        root: Option<&Path>,
        tracker: &Tracker,
        changed: Option<&HashSet<String>>,
    ) {
        self.updates += 1;
        if let Some(c) = changed {
            self.remove_changed(c);
        }
        let wanted = |u: &str| changed.is_none_or(|c| c.contains(&uri::key(u)));
        match root {
            Some(root) => {
                let mut files = Vec::new();
                walk(root, &mut files);
                for path in files {
                    if !path.to_string_lossy().ends_with(".groovy") {
                        continue;
                    }
                    let u = uri::file_uri(&path);
                    if tracker.is_open(&u) || !path.is_file() || !wanted(&u) {
                        continue;
                    }
                    self.add(SourceEntry {
                        name: path.to_string_lossy().into_owned(),
                        uri: u,
                        origin: Origin::Disk(path),
                    });
                }
                let root = normalize(root);
                for u in tracker.open_uris() {
                    let Some(p) = uri::path_of(&u) else {
                        continue;
                    };
                    if !normalize(&p).starts_with(&root) || !wanted(&u) {
                        continue;
                    }
                    self.add_open(&u, &p);
                }
            }
            None => {
                for u in tracker.open_uris() {
                    if !wanted(&u) {
                        continue;
                    }
                    if let Some(p) = uri::path_of(&u) {
                        self.add_open(&u, &p);
                    }
                }
            }
        }
    }

    fn add_open(&mut self, u: &str, path: &Path) {
        self.add(SourceEntry {
            name: path.to_string_lossy().into_owned(),
            uri: u.to_owned(),
            origin: Origin::Open(u.to_owned()),
        });
    }

    /// `compile(Phases.CANONICALIZATION)`: each source's node index, in source order.
    pub fn compile(
        &self,
        root: Option<&Path>,
        tracker: &Tracker,
        cp: &ClassPath,
    ) -> Vec<Vec<Value>> {
        let sources: Vec<Source> = self
            .sources
            .iter()
            .map(|s| {
                let text = match &s.origin {
                    Origin::Open(u) => tracker.text(u).unwrap_or_default().to_owned(),
                    Origin::Disk(p) => std::fs::read_to_string(p).unwrap_or_default(),
                };
                let path = Path::new(&s.name);
                let rel = root
                    .and_then(|r| path.strip_prefix(r).ok())
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned();
                Source { path: rel, text }
            })
            .collect();
        let compiled = compile(&sources, cp);
        let d = dump(&compiled);
        d["files"]
            .as_array()
            .map(|files| {
                files
                    .iter()
                    .map(|f| f["nodes"].as_array().cloned().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// `Files.walk`: depth first, directories in the order the file system lists them.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    out.push(dir.to_path_buf());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if is_dir {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// `Path.normalize()`: `.` and `..` resolved lexically.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
