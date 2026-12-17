//! Unit 7: `textDocument/definition` and `textDocument/typeDefinition`. Ports
//! `DefinitionProvider`, `TypeDefinitionProvider`, `ASTNodeVisitor.getNodeAtLineAndColumn` and
//! `GroovyASTUtils` (`getDefinition`, `getTypeDefinition`, `getTypeOfNode`, the call and member
//! lookups) over the mirror's node index.
//!
//! Java compares nodes by identity: a definition found through a type is the class member object
//! the requesting file was resolved against, and its location comes from the visitor's lookup
//! table. The mirror answers only when every file it reads is the one Java linked: each was
//! visited from its current compile, and none was compiled again after the requesting file (Java
//! keeps unchanged modules, so the requesting file still points at the older nodes). Anything
//! else, a lookup that could find a member Groovy generates as synthetic (the index does not
//! hold those), and a parameter default value's type (not indexed either) are left to the Java
//! server (`Err(Unanswered(line!()))`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use groovyls_resolve::types::Unit as Types;
use serde_json::{Value, json};

use crate::javamap::JavaMap;
use crate::visitor::{FileNodes, Node, Visitor};

mod completion;
mod definition;
mod hover;
mod references;
mod signature;

use hover::*;

/// No answer: where the Java server throws, or a case the mirror does not model (the server then
/// replies with an internal error, ADR-025); the line of `nav.rs` that gave up, for debugging.
#[derive(Debug)]
pub struct Unanswered(pub u32);

type R<T> = Result<T, Unanswered>;

const OBJECT: &str = "java.lang.Object";
const ACC_ENUM: i64 = 0x4000;
/// `TimSort` sorts fewer elements than this with a binary insertion sort, which is all the
/// mirror reproduces.
const MIN_MERGE: usize = 32;

/// A node in the index: file and position in its node list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct At {
    file: usize,
    idx: usize,
}

/// What `getDefinition` gives.
#[derive(Debug, Clone)]
enum Def {
    /// An indexed node.
    Node(At),
    /// The synthetic backing field of this property: not indexed.
    Backing(At),
    /// A node without a source position the visitor did not index: a member of a class outside
    /// the workspace, a class that is not a workspace class, the implicit `it`.
    Unplaced(Unplaced),
    /// A parameter the visitor did not index (of a closure or a loop): it has a position, but no
    /// entry in the lookup table, so its location takes the request's URI.
    Unindexed {
        span: [i64; 4],
        origin: String,
        name: String,
        /// The type of its default value, when it has one.
        default_type: Option<String>,
        dynamic: bool,
    },
}

/// A class by name, as the `ClassNode` a type points to.
enum Class {
    Workspace(At),
    External(std::rc::Rc<groovyls_classpath::ClassFacts>),
    /// Not found by the resolver: `ClassHelper.make(name)`, no members, superclass Object.
    Unresolved,
}

/// A node without a position, with what hover prints for it (`GroovyNodeToStringUtils`).
#[derive(Debug, Clone)]
enum Unplaced {
    /// A method or constructor of a class outside the workspace.
    Method {
        ret: String,
        text: String,
        /// `variableToString` of each parameter.
        params: Vec<String>,
        /// The node's identity: its class and place among the class's methods; `None` for a
        /// decompiled class's private method, a `LazyMethodNode` whose `equals` is false even
        /// for itself.
        key: Option<String>,
    },
    /// A field of a class outside the workspace, or the implicit `it`.
    Variable {
        origin: String,
        text: String,
        /// The node's identity; `None` for a decompiled class's private field (a `LazyFieldNode`,
        /// never equal to anything) and generated parameters; empty when the implicit `it`'s
        /// closure was not found.
        key: Option<String>,
    },
    /// A class outside the workspace, or one the resolver did not find, by name.
    Class { name: String },
}

/// A method or constructor a call can bind to.
#[derive(Debug, Clone)]
struct Candidate {
    def: Def,
    params: Vec<String>,
    ret: String,
}

pub struct Nav<'a> {
    v: &'a Visitor,
    types: &'a Types<'a>,
    /// The requesting file's index in `v.files`.
    request: Option<usize>,
    /// `Unit::added` now, by URI key.
    added: &'a HashMap<String, u64>,
    touched: RefCell<HashSet<usize>>,
    /// Class nodes by name (`getClassNodes()`), built on first use.
    classes: RefCell<Option<HashMap<String, Vec<At>>>>,
    /// How the latest compile differs from what the visitor indexed.
    linked: Linked,
}

/// The latest compile against the visitor's index. Groovy can parse a kept source again (one
/// that had no AST when the visitor indexed it) without the visitor seeing it: the requesting
/// file then links class nodes the index does not hold.
#[derive(Debug, Default, Clone)]
pub struct Linked {
    /// Files (URI keys) the visitor indexed with no AST and the latest compile parsed again.
    pub stale: HashSet<String>,
    /// Their top-level class names: Java links those class nodes, which the index does not hold.
    pub classes: HashSet<String>,
    /// Their nodes from the latest compile: the class nodes Java links, with no entry in the
    /// lookup table (no URI, no parent).
    pub files: Vec<FileNodes>,
}

impl<'a> Nav<'a> {
    pub fn new(
        v: &'a Visitor,
        types: &'a Types<'a>,
        added: &'a HashMap<String, u64>,
        request_key: &str,
        linked: Linked,
    ) -> Self {
        Nav {
            v,
            types,
            added,
            request: v.files.iter().position(|f| f.key == request_key),
            touched: RefCell::new(HashSet::new()),
            classes: RefCell::new(None),
            linked,
        }
    }

    /// A file of the visitor, or past them one of `linked.files` (compiled, not indexed).
    fn file(&self, at: At) -> &FileNodes {
        match self.v.files.get(at.file) {
            Some(f) => f,
            None => &self.linked.files[at.file - self.v.files.len()],
        }
    }

    fn node(&self, at: At) -> &Node {
        &self.file(at).nodes[at.idx]
    }

    /// When a file's nodes were compiled: a visitor file's `added`, an unindexed file's the
    /// latest compile.
    fn version(&self, file: usize) -> u64 {
        match self.v.files.get(file) {
            Some(f) => f.added,
            None => self.added.values().copied().max().unwrap_or(0),
        }
    }

    /// Whether the node has no entry in the visitor's lookup table.
    fn unindexed(&self, at: At) -> bool {
        at.file >= self.v.files.len()
    }

    fn kind(&self, at: At) -> &str {
        &self.node(at).kind
    }

    fn fact(&self, at: At, key: &str) -> Option<&str> {
        self.node(at).facts[key].as_str()
    }

    fn touch(&self, file: usize) {
        self.touched.borrow_mut().insert(file);
    }

    /// Every file read is the one the requesting file's module was linked with.
    fn check_linked(&self) -> R<()> {
        let request = self.request.ok_or(Unanswered(line!()))?;
        let added = |f: usize| self.v.files[f].added;
        for &f in self.touched.borrow().iter() {
            let at = At { file: f, idx: 0 };
            // a rewrite the resolver does not make: the file's shape may differ from Java's
            if self
                .file(at)
                .nodes
                .iter()
                .any(|n| n.facts["unmodelled"].as_bool() == Some(true))
            {
                return Err(Unanswered(line!()));
            }
            if self.unindexed(at) {
                // parsed again in the latest compile: linked only by files compiled then
                if self.version(f) > added(request) {
                    return Err(Unanswered(line!()));
                }
                continue;
            }
            let current = self.added.get(&self.v.files[f].key);
            if current != Some(&added(f)) || (f != request && added(f) > added(request)) {
                return Err(Unanswered(line!()));
            }
        }
        Ok(())
    }

    fn parent(&self, at: At) -> Option<At> {
        if self.unindexed(at) {
            return None;
        }
        match self.node(at).parent {
            Some(Ok(idx)) => Some(At { file: at.file, idx }),
            _ => None,
        }
    }

    /// The first index of the same node: the visitor indexes some nodes twice (a property's
    /// initial value, through the property and its backing field).
    fn canon(&self, at: At) -> At {
        match self.node(at).facts["dup"].as_u64() {
            Some(first) => At {
                file: at.file,
                idx: first as usize,
            },
            None => at,
        }
    }

    /// The node's children in visit order, each once; the lookup table records the parent of a
    /// node's last visit, which may be any copy of the parent.
    fn children(&self, at: At) -> Vec<At> {
        let me = self.canon(at);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (idx, n) in self.file(at).nodes.iter().enumerate() {
            let Some(Ok(p)) = n.parent else { continue };
            let child = At { file: at.file, idx };
            if self.canon(At {
                file: at.file,
                idx: p,
            }) == me
                && seen.insert(self.canon(child))
            {
                out.push(self.canon(child));
            }
        }
        out
    }

    fn child(&self, at: At, i: usize) -> Option<At> {
        self.children(at).get(i).copied()
    }

    // --- getNodeAtLineAndColumn

    /// The containing node with the latest start, then the earliest end, then the innermost.
    fn node_at(&self, file: usize, line: i64, character: i64) -> R<Option<At>> {
        let nodes = &self.v.files[file].nodes;
        let pos = (line, character);
        // `nodeToRange` is a HashMap: class nodes are keys by name, so equal ones share the
        // range of the last one put
        let mut ranges: HashMap<EqKey, (Pos, Pos)> = HashMap::new();
        let mut found = Vec::new();
        for (idx, n) in nodes.iter().enumerate() {
            if n.line == -1 {
                continue;
            }
            let Some(r) = range(n) else { continue };
            if pos >= r.0 && pos <= r.1 {
                let at = At { file, idx };
                ranges.insert(self.eq_key(at), r);
                found.push(at);
            }
        }
        if found.len() >= MIN_MERGE {
            return Err(Unanswered(line!()));
        }
        let cmp = |a: &At, b: &At| -> i32 {
            let (ra, rb) = (ranges[&self.eq_key(*a)], ranges[&self.eq_key(*b)]);
            let c = compare(rb.0, ra.0);
            if c != 0 {
                return c;
            }
            let c = compare(ra.1, rb.1);
            if c != 0 {
                return c;
            }
            if self.contains(*a, *b) {
                if is_class(self.kind(*a)) && self.kind(*b) == "ConstructorNode" {
                    return -1;
                }
                return 1;
            } else if self.contains(*b, *a) {
                if is_class(self.kind(*b)) && self.kind(*a) == "ConstructorNode" {
                    return 1;
                }
                return -1;
            }
            0
        };
        binary_sort(&mut found, cmp);
        Ok(found.first().copied())
    }

    /// The identity `equals` gives: by name for class nodes.
    fn eq_key(&self, at: At) -> EqKey {
        if is_class(self.kind(at)) {
            EqKey::Class(self.class_name(at))
        } else {
            EqKey::Node(self.canon(at))
        }
    }

    fn class_name(&self, at: At) -> String {
        self.fact(at, "resolved")
            .or(self.node(at).name.as_deref())
            .unwrap_or_default()
            .to_owned()
    }

    fn contains(&self, ancestor: At, descendant: At) -> bool {
        let key = self.eq_key(ancestor);
        let mut current = self.parent(descendant);
        let mut guard = 0;
        while let Some(c) = current {
            if self.eq_key(c) == key {
                return true;
            }
            guard += 1;
            if guard > 10_000 {
                return false;
            }
            current = self.parent(c);
        }
        false
    }
}

type Pos = (i64, i64);

const ACC_PUBLIC: i64 = 0x0001;

const ACC_PRIVATE: i64 = 0x0002;

const ACC_PROTECTED: i64 = 0x0004;

const ACC_STATIC: i64 = 0x0008;

const ACC_FINAL: i64 = 0x0010;

const ACC_INTERFACE: i64 = 0x0200;

const ACC_ABSTRACT: i64 = 0x0400;

/// The files Groovy parsed again after the visitor indexed them without an AST.
pub fn linked(v: &Visitor, compiled: &[(String, String, Vec<Value>)]) -> Linked {
    let mut out = Linked::default();
    for (key, uri, nodes) in compiled {
        // Groovy parses a kept source again only when it has no AST: the visitor indexed nothing
        // for it, and the latest compile has its nodes. Kept modules with an AST stay as indexed.
        let indexed_nothing = v.get(key).is_none_or(|f| f.nodes.is_empty());
        if !(indexed_nothing && !nodes.is_empty()) {
            continue;
        }
        out.stale.insert(key.clone());
        let mut unindexed = Visitor::default();
        unindexed.put(key.clone(), uri.clone(), nodes, 0);
        out.files.extend(unindexed.files);
        for n in nodes {
            let top = n["parent"]
                .as_u64()
                .and_then(|p| nodes.get(p as usize))
                .is_some_and(|p| p["kind"] == "ModuleNode");
            if top && is_class(n["kind"].as_str().unwrap_or_default()) {
                let name = n["resolved"]
                    .as_str()
                    .or(n["name"].as_str())
                    .unwrap_or_default();
                out.classes.insert(name.to_owned());
            }
        }
    }
    out
}

/// Whether the visitor holds a node containing the position (`getNodeAtLineAndColumn` is not
/// null): the Java server then answers without a placeholder edit.
pub fn has_node_at(v: &Visitor, key: &str, line: i64, character: i64) -> bool {
    v.get(key).is_some_and(|f| {
        f.nodes.iter().any(|n| {
            n.line != -1
                && range(n).is_some_and(|r| (line, character) >= r.0 && (line, character) <= r.1)
        })
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum EqKey {
    Node(At),
    Class(String),
}

fn is_class(kind: &str) -> bool {
    kind.ends_with("ClassNode")
}

fn is_property_expression(kind: &str) -> bool {
    kind == "PropertyExpression" || kind == "AttributeExpression"
}

fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "int" | "long" | "short" | "byte" | "char" | "boolean" | "float" | "double" | "void"
    )
}

/// The component type of an array type name (`[Ljava.lang.String;`, `[I`, `Foo[]`).
fn component_of(name: &str) -> Option<String> {
    if let Some(c) = name.strip_suffix("[]") {
        return Some(c.to_owned());
    }
    let rest = name.strip_prefix('[')?;
    Some(match rest.as_bytes().first()? {
        b'L' => rest.get(1..rest.len().saturating_sub(1))?.to_owned(),
        b'[' => rest.to_owned(),
        b'I' => "int".into(),
        b'J' => "long".into(),
        b'S' => "short".into(),
        b'B' => "byte".into(),
        b'C' => "char".into(),
        b'Z' => "boolean".into(),
        b'F' => "float".into(),
        b'D' => "double".into(),
        _ => return None,
    })
}

/// `ClassNode.equals`: arrays by component, others by name.
fn same_type(a: &str, b: &str) -> bool {
    match (component_of(a), component_of(b)) {
        (Some(x), Some(y)) => same_type(&x, &y),
        (None, None) => a == b,
        _ => false,
    }
}

/// `GroovyLanguageServerUtils.createGroovyPosition`.
fn position(line: i64, column: i64) -> Option<Pos> {
    if line == -1 {
        return None;
    }
    let column = if column == -1 { 0 } else { column };
    Some((
        if line > 0 { line - 1 } else { line },
        if column > 0 { column - 1 } else { column },
    ))
}

/// `astNodeToRange`.
fn range(n: &Node) -> Option<(Pos, Pos)> {
    let start = position(n.line, n.column)?;
    let end = position(n.last_line, n.last_column).unwrap_or(start);
    Some((start, end))
}

fn location(uri: &str, n: &Node) -> Value {
    let (s, e) = range(n).unwrap_or(((0, 0), (0, 0)));
    json!({
        "range": {
            "end": {"character": e.1, "line": e.0},
            "start": {"character": s.1, "line": s.0},
        },
        "uri": uri,
    })
}

/// `Positions.COMPARATOR`.
fn compare(a: Pos, b: Pos) -> i32 {
    if a.0 != b.0 {
        return (a.0 - b.0).signum() as i32;
    }
    (a.1 - b.1).signum() as i32
}

/// `TimSort` below `MIN_MERGE`: the initial run (reversed when strictly descending), then a
/// binary insertion sort. The comparator need not be consistent, so this order is the one Java
/// gets.
fn binary_sort<T: Copy>(a: &mut [T], cmp: impl Fn(&T, &T) -> i32) {
    let n = a.len();
    if n < 2 {
        return;
    }
    // countRunAndMakeAscending
    let mut run = 2;
    if cmp(&a[1], &a[0]) < 0 {
        while run < n && cmp(&a[run], &a[run - 1]) < 0 {
            run += 1;
        }
        a[..run].reverse();
    } else {
        while run < n && cmp(&a[run], &a[run - 1]) >= 0 {
            run += 1;
        }
    }
    for start in run..n {
        let pivot = a[start];
        let (mut left, mut right) = (0, start);
        while left < right {
            let mid = (left + right) / 2;
            if cmp(&pivot, &a[mid]) < 0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        a.copy_within(left..start, left + 1);
        a[left] = pivot;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_sort_is_stable_and_sorts() {
        let mut v = vec![(3, 'a'), (1, 'b'), (3, 'c'), (2, 'd'), (1, 'e')];
        binary_sort(&mut v, |x, y| x.0 - y.0);
        assert_eq!(v, vec![(1, 'b'), (1, 'e'), (2, 'd'), (3, 'a'), (3, 'c')]);
        let mut d = vec![5, 4, 3, 2, 1];
        binary_sort(&mut d, |x, y| x - y);
        assert_eq!(d, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn array_names_give_their_component() {
        assert_eq!(
            component_of("[Ljava.lang.String;").as_deref(),
            Some("java.lang.String")
        );
        assert_eq!(component_of("[I").as_deref(), Some("int"));
        assert_eq!(component_of("Foo[]").as_deref(), Some("Foo"));
        assert_eq!(component_of("Foo"), None);
        assert!(same_type("Foo[]", "[LFoo;"));
    }

    #[test]
    fn positions_convert_as_groovy_positions_do() {
        assert_eq!(position(1, 1), Some((0, 0)));
        assert_eq!(position(3, -1), Some((2, 0)));
        assert_eq!(position(-1, 4), None);
    }
}
