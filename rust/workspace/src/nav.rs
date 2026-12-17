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
//! server (`Err(Fallback(line!()))`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use groovyls_resolve::types::Unit as Types;
use serde_json::{Value, json};

use crate::javamap::JavaMap;
use crate::visitor::{FileNodes, Node, Visitor};

/// No answer: where the Java server throws, or a case the mirror does not model (the server then
/// replies with an internal error, ADR-025); the line of `nav.rs` that gave up, for debugging.
#[derive(Debug)]
pub struct Fallback(pub u32);

type R<T> = Result<T, Fallback>;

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

    /// `HoverProvider.provideHover`: `null`, or the node printed as Groovy with its Groovydoc.
    pub fn hover(&self, line: i64, character: i64) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(Value::Null);
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(Value::Null);
        };
        let answer = match self.get_definition(offset, false)? {
            None => Value::Null,
            Some(def) => match self.content(&def)? {
                None => Value::Null,
                Some(content) => {
                    let mut value = format!("```groovy\n{content}\n```");
                    if let Some(doc) = self.doc(&def) {
                        value.push_str("\n\n---\n\n");
                        value.push_str(&groovydoc_markdown(doc)?);
                    }
                    json!({"contents": {"kind": "markdown", "value": value}})
                }
            },
        };
        self.check_linked()?;
        Ok(answer)
    }

    /// `HoverProvider.getContent`.
    fn content(&self, def: &Def) -> R<Option<String>> {
        Ok(Some(match def {
            Def::Node(at) => {
                let kind = self.kind(*at);
                if is_class(kind) {
                    self.class_text(*at)
                } else if kind == "MethodNode" || kind == "ConstructorNode" {
                    self.method_text(*at)?
                } else if kind == "FieldNode" {
                    let ty = self.variable_type(def)?;
                    format!(
                        "{}{} {}",
                        field_modifiers(self.node(*at).modifiers),
                        name_without_package(&ty),
                        self.node(*at).name.as_deref().unwrap_or_default()
                    )
                } else if matches!(kind, "VariableExpression" | "Parameter" | "PropertyNode") {
                    let ty = self.variable_type(def)?;
                    format!(
                        "{} {}",
                        name_without_package(&ty),
                        self.node(*at).name.as_deref().unwrap_or_default()
                    )
                } else {
                    return Ok(None);
                }
            }
            Def::Backing(p) => {
                // AstBuilder: the field gets the property's modifiers, private instead of public
                let modifiers = (self.node(*p).modifiers & !ACC_PUBLIC) | ACC_PRIVATE;
                format!(
                    "{}{} {}",
                    field_modifiers(modifiers),
                    name_without_package(&self.variable_type(def)?),
                    self.node(*p).name.as_deref().unwrap_or_default()
                )
            }
            Def::Unindexed {
                origin,
                name,
                default_type,
                dynamic,
                ..
            } => {
                let ty = match default_type {
                    Some(t) if *dynamic => t,
                    _ => origin,
                };
                format!("{} {name}", name_without_package(ty))
            }
            Def::Unplaced(Unplaced::Method { text, .. })
            | Def::Unplaced(Unplaced::Variable { text, .. }) => text.clone(),
            Def::Unplaced(Unplaced::Class { name }) => self.external_class_text(name)?,
        }))
    }

    /// `getTypeOfNode` of a variable hover prints; Java fails on a null type.
    fn variable_type(&self, def: &Def) -> R<String> {
        let ty = match def {
            Def::Node(at) if self.kind(*at) == "VariableExpression" => self.type_of(*at)?,
            Def::Node(at) if self.kind(*at) == "Parameter" => Some(self.parameter_type(*at)?),
            _ => self.type_of_variable(def)?,
        };
        ty.ok_or(Fallback(line!()))
    }

    /// `getTypeOfNode` of a parameter: its declared type, unless it is dynamic with a default
    /// value (whose type the index does not hold).
    fn parameter_type(&self, p: At) -> R<String> {
        let facts = &self.node(p).facts;
        if facts["dynamic"].as_bool() == Some(true) {
            match facts["hasDefault"].as_bool() {
                Some(false) => {}
                Some(true) => {
                    return Ok(self
                        .fact(p, "defaultType")
                        .ok_or(Fallback(line!()))?
                        .to_owned());
                }
                None => return Err(Fallback(line!())),
            }
        }
        Ok(self
            .fact(p, "originType")
            .ok_or(Fallback(line!()))?
            .to_owned())
    }

    /// `classToString` of a source class.
    fn class_text(&self, at: At) -> String {
        let n = self.node(at);
        class_text(
            &self.class_name(at),
            n.modifiers,
            n.facts["syntheticPublic"].as_bool() == Some(true),
            self.fact(at, "super"),
        )
    }

    /// `variableToString` of a source method's parameters.
    fn param_texts(&self, at: At) -> R<Vec<String>> {
        self.children(at)
            .into_iter()
            .filter(|p| self.kind(*p) == "Parameter")
            .map(|p| {
                Ok(format!(
                    "{} {}",
                    name_without_package(&self.parameter_type(p)?),
                    self.node(p).name.as_deref().unwrap_or_default()
                ))
            })
            .collect()
    }

    /// `methodToString` / `constructorToString` of a source method.
    fn method_text(&self, at: At) -> R<String> {
        let params = self.param_texts(at)?.join(", ");
        let n = self.node(at);
        if n.kind == "ConstructorNode" {
            let class = self.parent(at).ok_or(Fallback(line!()))?;
            return Ok(format!("{}({params})", self.class_name(class)));
        }
        let synthetic_public = n.facts["syntheticPublic"].as_bool() == Some(true);
        let ret = self.fact(at, "returnType").ok_or(Fallback(line!()))?;
        Ok(format!(
            "{}{} {}({params})",
            method_modifiers(n.modifiers, synthetic_public),
            name_without_package(ret),
            n.name.as_deref().unwrap_or_default()
        ))
    }

    /// The Groovydoc of an annotated node.
    fn doc(&self, def: &Def) -> Option<&str> {
        match def {
            Def::Node(at) | Def::Backing(at) if self.kind(*at) != "VariableExpression" => {
                self.node(*at).facts["doc"].as_str()
            }
            _ => None,
        }
    }

    /// `classToString` of a class outside the workspace (or not resolved): never synthetic
    /// public.
    fn external_class_text(&self, name: &str) -> R<String> {
        // primitives and JVM-named arrays are backed by a java.lang.Class: public abstract
        // final; arrays of other types are plain public class nodes
        if is_primitive(name) || name.starts_with('[') {
            return Ok(class_text(
                name,
                ACC_PUBLIC | ACC_ABSTRACT | ACC_FINAL,
                false,
                None,
            ));
        }
        if component_of(name).is_some() {
            return Ok(class_text(name, ACC_PUBLIC, false, Some(OBJECT)));
        }
        // a class Java links but does not index: a reference to it shows its facts
        if let Some(c) = self.workspace_class(name)? {
            return Ok(class_text(
                name,
                self.node(c).modifiers,
                false,
                self.fact(c, "super"),
            ));
        }
        Ok(match self.types.external(name) {
            Some(f) => class_text(
                &f.name,
                i64::from(f.modifiers),
                false,
                f.super_class.as_ref().map(|s| s.name.as_str()),
            ),
            None => class_text(name, ACC_PUBLIC, false, Some(OBJECT)),
        })
    }

    /// `CompletionProvider.provideCompletion`: the items, or a `CompletionList` marked
    /// incomplete when the type list reached Java's 1000-name cap.
    pub fn completion(
        &self,
        line: i64,
        character: i64,
        index: Option<&groovyls_classpath::ClassIndex>,
    ) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(json!([]));
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(json!([]));
        };
        let mut c = Completion {
            nav: self,
            index,
            pos: (line, character),
            items: Vec::new(),
            incomplete: false,
        };
        let parent = self.parent(offset);
        let kind = self.kind(offset).to_owned();
        let parent_kind = parent.map(|p| self.kind(p).to_owned()).unwrap_or_default();
        if is_property_expression(&kind) {
            c.add_property(offset)?;
        } else if let Some(p) = parent.filter(|_| is_property_expression(&parent_kind)) {
            c.add_property(p)?;
        } else if kind == "MethodCallExpression" {
            c.add_call(offset)?;
        } else if kind == "ConstructorCallExpression" {
            c.add_constructor_call(offset)?;
        } else if let Some(p) = parent.filter(|_| parent_kind == "MethodCallExpression") {
            c.add_call(p)?;
        } else if kind == "VariableExpression" {
            c.add_variable(offset)?;
        } else if kind == "ImportNode" {
            c.add_import_items(offset)?;
        } else if is_class(&kind) {
            c.add_class_reference(offset)?;
        } else if kind == "MethodNode" || kind == "ConstructorNode" || kind.ends_with("Statement") {
            c.scope(offset, "")?;
        }
        self.check_linked()?;
        Ok(if c.incomplete {
            json!({"isIncomplete": true, "items": c.items})
        } else {
            Value::Array(c.items)
        })
    }

    /// `SignatureHelpProvider.provideSignatureHelp`.
    pub fn signature_help(&self, line: i64, character: i64) -> R<Value> {
        let empty = json!({"activeParameter": -1, "activeSignature": -1, "signatures": []});
        let Some(file) = self.request else {
            return Ok(empty);
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(empty);
        };
        if self.kind(offset) != "ArgumentListExpression" {
            self.check_linked()?;
            return Ok(empty);
        }
        let Some(call) = self.parent(offset) else {
            return Ok(empty);
        };
        if !matches!(
            self.kind(call),
            "MethodCallExpression" | "ConstructorCallExpression" | "StaticMethodCallExpression"
        ) {
            // `(MethodCall) parentNode` throws
            return Err(Fallback(line!()));
        }
        let expressions = self.children(offset);
        let active = self.active_parameter(line, character, &expressions);
        let (candidates, _) = self.overloads(call)?;
        if candidates.is_empty() {
            self.check_linked()?;
            return Ok(empty);
        }
        let mut signatures = Vec::new();
        for c in &candidates {
            let (label, params, doc) = match &c.def {
                Def::Node(m) => (
                    self.method_text(*m)?,
                    self.param_texts(*m)?,
                    self.node(*m).facts["doc"].as_str(),
                ),
                Def::Unplaced(Unplaced::Method { text, params, .. }) => {
                    (text.clone(), params.clone(), None)
                }
                _ => return Err(Fallback(line!())),
            };
            let mut sig = json!({
                "label": label,
                "parameters": params.iter().map(|p| json!({"label": p})).collect::<Vec<_>>(),
            });
            if let Some(d) = doc {
                sig["documentation"] = json!({"kind": "markdown", "value": groovydoc_markdown(d)?});
            }
            signatures.push(sig);
        }
        // `indexOf` goes through `equals`: a lazy class-path proxy is never found
        let best = self.best_overload(call, active)?;
        let best_key = match &best {
            Some(b) => self.identity(&b.def)?,
            None => None,
        };
        let mut active_signature = -1i64;
        if let Some(key) = best_key {
            for (i, c) in candidates.iter().enumerate() {
                if self.identity(&c.def)?.as_ref() == Some(&key) {
                    active_signature = i as i64;
                    break;
                }
            }
        }
        self.check_linked()?;
        Ok(json!({
            "activeParameter": active,
            "activeSignature": active_signature,
            "signatures": signatures,
        }))
    }

    /// `getActiveParameter`: the first argument ending at or after the position.
    fn active_parameter(&self, line: i64, character: i64, expressions: &[At]) -> i64 {
        for (i, e) in expressions.iter().enumerate() {
            let Some((_, end)) = range(self.node(*e)) else {
                continue;
            };
            if line < end.0 || (line == end.0 && character <= end.1) {
                return i as i64;
            }
        }
        expressions.len() as i64
    }

    /// `getClassNodes()`: every class the visitor indexed with the module as its parent.
    fn class_nodes(&self) -> R<Vec<At>> {
        let mut out = Vec::new();
        // a file indexed without an AST holds no class node here, as in Java
        for (file, f) in self.v.files.iter().enumerate() {
            for (idx, n) in f.nodes.iter().enumerate() {
                let at = At { file, idx };
                if is_class(&n.kind)
                    && n.facts.get("dup").is_none()
                    && matches!(self.parent(at), Some(p) if self.kind(p) == "ModuleNode")
                {
                    self.touch(file);
                    out.push(at);
                }
            }
        }
        Ok(out)
    }

    /// The file's `getImports()` (no star or static imports), each once, in order.
    fn regular_imports(&self, file: usize) -> Vec<At> {
        self.v.files[file]
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.kind == "ImportNode"
                    && n.facts.get("dup").is_none()
                    && n.name
                        .as_deref()
                        .is_some_and(|t| !t.starts_with("import static ") && !t.ends_with(".*"))
            })
            .map(|(idx, _)| At { file, idx })
            .collect()
    }

    /// A source class's `getFields()` and `getMethods()`.
    fn declared_members(&self, class: At) -> R<(Vec<Member>, Vec<Member>)> {
        let facts = &self.node(class).facts;
        let list = |key: &str| -> R<Vec<Member>> {
            facts[key]
                .as_array()
                .ok_or(Fallback(line!()))?
                .iter()
                .map(|m| {
                    Ok(Member {
                        name: m["name"].as_str().ok_or(Fallback(line!()))?.to_owned(),
                        is_static: m["static"].as_bool() == Some(true),
                        doc: m["doc"].as_str().map(str::to_owned),
                    })
                })
                .collect()
        };
        Ok((list("fields")?, list("methods")?))
    }

    /// A class's fields and methods, whether it is an interface, its interfaces and superclass.
    fn members_of(&self, name: &str) -> R<ClassMembers> {
        if is_primitive(name) {
            return Ok((vec![], vec![], false, vec![], None));
        }
        if component_of(name).is_some() {
            return Ok((vec![], vec![], false, vec![], Some(OBJECT.into())));
        }
        Ok(match self.class(name)? {
            Class::Workspace(c) => {
                let (f, m) = self.declared_members(c)?;
                let n = self.node(c);
                let interfaces = self
                    .fact(c, "interfaces")
                    .unwrap_or_default()
                    .split(',')
                    .filter(|i| !i.is_empty())
                    .map(str::to_owned)
                    .collect();
                (
                    f,
                    m,
                    n.modifiers & ACC_INTERFACE != 0,
                    interfaces,
                    self.fact(c, "super").map(str::to_owned),
                )
            }
            Class::External(facts) => (
                facts
                    .fields
                    .iter()
                    .map(|f| Member {
                        name: f.name.clone(),
                        is_static: f.modifiers & 0x0008 != 0,
                        doc: None,
                    })
                    .collect(),
                facts
                    .methods
                    .iter()
                    .map(|m| Member {
                        name: m.name.clone(),
                        is_static: m.modifiers & 0x0008 != 0,
                        doc: None,
                    })
                    .collect(),
                facts.is_interface(),
                facts.interfaces.iter().map(|i| i.name.clone()).collect(),
                facts.super_class.as_ref().map(|s| s.name.clone()),
            ),
            Class::Unresolved => (
                vec![],
                vec![],
                false,
                vec![],
                (name != OBJECT).then(|| OBJECT.into()),
            ),
        })
    }

    /// `ReferenceProvider.provideReferences`: the locations of the references.
    pub fn references(&self, line: i64, character: i64) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(json!([]));
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(json!([]));
        };
        let refs = self.references_of(offset)?;
        // Groovy's ImportNode.hashCode() returns 0 the first time it is asked: the visitor's
        // lookup table never finds an import again, so its URI is null and
        // `astNodeToLocation` throws: the request fails with an internal error, as in Java.
        if refs
            .iter()
            .any(|at| self.kind(*at) == "ImportNode" && self.node(*at).line != -1)
        {
            return Err(Fallback(line!()));
        }
        Ok(Value::Array(
            refs.into_iter()
                .filter(|at| self.node(*at).line != -1)
                .map(|at| location(&self.file(at).uri, self.node(at)))
                .collect(),
        ))
    }

    /// `RenameProvider.provideRename`: a workspace edit with the references renamed in the open
    /// documents (`text_of` gives an open document's text).
    pub fn rename(
        &self,
        line: i64,
        character: i64,
        new_name: &str,
        text_of: &dyn Fn(&str) -> Option<String>,
    ) -> R<Value> {
        let empty = json!({"documentChanges": []});
        let Some(file) = self.request else {
            return Ok(empty);
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(empty);
        };
        let mut changes: JavaMap<String, Vec<Value>> = JavaMap::default();
        for at in self.references_of(offset)? {
            // an import has no URI in the lookup table (see `references`): the request's is used,
            // and imports get no edit anyway
            if self.kind(at) == "ImportNode" {
                continue;
            }
            let uri = self.file(at).uri.clone();
            let n = self.node(at);
            let Some(node_range) = range(n) else { continue };
            let start = node_range.0;
            let Some(text) = text_of(&uri) else { continue };
            let contents = node_text(&text, node_range)?;
            let len = contents.len() as i64;
            let edit_range = match self.kind(at) {
                k if is_class(k) => {
                    if self.parent(at).is_none() {
                        // a class without a parent would also get a RenameFile
                        return Err(Fallback(line!()));
                    }
                    let name = self.class_name(at);
                    let simple = name_without_package(&name);
                    // `dollarIndex != 01`: the outer prefix goes, unless `$` is the second char
                    let simple = match simple.find('$') {
                        Some(1) => simple,
                        Some(i) => &simple[i + 1..],
                        None => simple,
                    };
                    class_name_range(&contents, simple)?
                }
                "MethodNode" | "ConstructorNode" => {
                    method_name_range(&contents, n.name.as_deref().unwrap_or_default())?
                }
                "PropertyNode" => word_range(&contents, n.name.as_deref().unwrap_or_default())?,
                "ConstantExpression" | "VariableExpression" => Some((0, len)),
                _ => None,
            };
            let Some((from, to)) = edit_range else {
                continue;
            };
            let edit = json!({
                "newText": new_name,
                "range": {
                    "end": {"character": start.1 + to, "line": start.0},
                    "start": {"character": start.1 + from, "line": start.0},
                },
            });
            if let Some(list) = changes.get_mut(&uri) {
                list.push(edit);
            } else {
                let hash = groovyls_resolve::java::string_hash(&uri);
                changes.put(uri, vec![edit], hash);
            }
        }
        let mut document_changes = Vec::new();
        for (uri, edits) in changes.iter() {
            document_changes.insert(
                0,
                json!({"edits": edits, "textDocument": {"uri": uri, "version": null}}),
            );
        }
        Ok(json!({ "documentChanges": document_changes }))
    }

    /// `GroovyASTUtils.getReferences`: every indexed node whose definition is the same node as
    /// the offset node's (by identity; class nodes by name), in every file.
    fn references_of(&self, offset: At) -> R<Vec<At>> {
        let Some(def) = self.get_definition(offset, true)? else {
            self.check_linked()?;
            return Ok(vec![]);
        };
        let key = self.identity(&def)?;
        self.check_linked()?;
        // a definition that equals nothing, not even itself
        let Some(key) = key else {
            return Ok(vec![]);
        };
        // Java checks the offset node's position, not the reference's
        if self.node(offset).line == -1 {
            return Ok(vec![]);
        }
        for f in &self.v.files {
            if self.added.get(&f.key) != Some(&f.added) {
                return Err(Fallback(line!()));
            }
            if f.nodes
                .iter()
                .any(|n| n.facts["unmodelled"].as_bool() == Some(true))
            {
                return Err(Fallback(line!()));
            }
        }
        let mut out = Vec::new();
        for (file, f) in self.v.files.iter().enumerate() {
            for idx in 0..f.nodes.len() {
                let at = At { file, idx };
                self.touched.borrow_mut().clear();
                let other = self.get_definition(at, false)?;
                // Files compiled after this one: it still points at their older nodes.
                let stale: Vec<usize> = self
                    .touched
                    .borrow()
                    .iter()
                    .copied()
                    .filter(|t| *t != file && self.version(*t) > f.added)
                    .collect();
                if !stale.is_empty() {
                    match &other {
                        // an older node is another object: never the definition
                        Some(Def::Node(d)) | Some(Def::Backing(d))
                            if stale.contains(&d.file) && !is_class(self.kind(*d)) =>
                        {
                            continue;
                        }
                        // class nodes compare by name, whatever version
                        Some(Def::Node(d))
                            if is_class(self.kind(*d)) && stale.iter().all(|t| *t == d.file) => {}
                        // found through an older file: Java's answer may differ
                        _ => return Err(Fallback(line!())),
                    }
                }
                let other_key = match &other {
                    Some(o) => self.identity(o)?,
                    None => None,
                };
                if other_key.as_ref() == Some(&key) {
                    out.push(at);
                }
            }
        }
        Ok(out)
    }

    /// What `equals` compares a definition by; `None` when it equals nothing (decompiled
    /// class-path members).
    fn identity(&self, def: &Def) -> R<Option<String>> {
        Ok(Some(match def {
            Def::Node(at) if is_class(self.kind(*at)) => format!("class {}", self.class_name(*at)),
            Def::Node(at) => {
                let c = self.canon(*at);
                format!("node {} {}", c.file, c.idx)
            }
            Def::Backing(at) => {
                let c = self.canon(*at);
                format!("backing {} {}", c.file, c.idx)
            }
            Def::Unplaced(Unplaced::Method { key, .. }) => match key {
                Some(k) => format!("method {k}"),
                None => return Ok(None),
            },
            Def::Unplaced(Unplaced::Variable { key, .. }) => match key.as_deref() {
                // an implicit `it` or catch parameter whose declaring node was not found
                Some("") => return Err(Fallback(line!())),
                Some(k) => format!("variable {k}"),
                None => return Ok(None),
            },
            Def::Unplaced(Unplaced::Class { name }) => format!("class {name}"),
            Def::Unindexed { span, .. } => {
                format!("param {} {:?}", self.request.unwrap_or_default(), span)
            }
        }))
    }

    /// The provider's answer: `[]` or one location.
    pub fn definition(
        &self,
        type_definition: bool,
        request_uri: &str,
        line: i64,
        character: i64,
    ) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(json!([]));
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(json!([]));
        };
        let def = if type_definition {
            self.type_definition(offset)?
        } else {
            self.get_definition(offset, true)?
        };
        let location = match def {
            Some(Def::Node(at)) => {
                let n = self.node(at);
                if n.line == -1 || n.column == -1 {
                    None
                } else if self.unindexed(at) {
                    // `getURI` is null: the request's URI
                    Some(location(request_uri, n))
                } else {
                    Some(location(&self.file(at).uri, n))
                }
            }
            // not in the lookup table: `getURI` is null and the request's URI is used
            Some(Def::Backing(at)) => {
                let n = self.node(at);
                (n.line != -1 && n.column != -1).then(|| location(request_uri, n))
            }
            Some(Def::Unindexed { span, .. }) => (span[0] != -1 && span[1] != -1).then(|| {
                let n = Node {
                    line: span[0],
                    column: span[1],
                    last_line: span[2],
                    last_column: span[3],
                    ..self.node(offset).clone()
                };
                location(request_uri, &n)
            }),
            Some(Def::Unplaced(_)) | None => None,
        };
        self.check_linked()?;
        Ok(Value::Array(location.into_iter().collect()))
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
        let request = self.request.ok_or(Fallback(line!()))?;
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
                return Err(Fallback(line!()));
            }
            if self.unindexed(at) {
                // parsed again in the latest compile: linked only by files compiled then
                if self.version(f) > added(request) {
                    return Err(Fallback(line!()));
                }
                continue;
            }
            let current = self.added.get(&self.v.files[f].key);
            if current != Some(&added(f)) || (f != request && added(f) > added(request)) {
                return Err(Fallback(line!()));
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
            return Err(Fallback(line!()));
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

    // --- GroovyASTUtils.getDefinition

    fn get_definition(&self, at: At, strict: bool) -> R<Option<Def>> {
        let parent = self.parent(at);
        let mut node = at;
        if self.kind(at) == "ExpressionStatement" {
            match self.child(at, 0) {
                Some(e) => node = e,
                // an EmptyExpression, which the index does not hold
                None => return Ok(None),
            }
        }
        let kind = self.kind(node).to_owned();
        Ok(match kind.as_str() {
            k if is_class(k) => self.original_class(&self.class_name(node), strict)?,
            "ConstructorCallExpression" => self.method_from_call(node)?.map(|c| c.def),
            "DeclarationExpression" => {
                let left = self.child(node, 0).ok_or(Fallback(line!()))?;
                if self.kind(left) == "VariableExpression" {
                    let origin = self
                        .fact(left, "originType")
                        .ok_or(Fallback(line!()))?
                        .to_owned();
                    self.original_class(&origin, strict)?
                } else {
                    None
                }
            }
            "ClassExpression" => {
                let t = self.fact(node, "type").ok_or(Fallback(line!()))?.to_owned();
                self.original_class(&t, strict)?
            }
            "ImportNode" => match self.fact(node, "importType") {
                Some(t) => self.original_class(t, strict)?,
                None => None,
            },
            "MethodNode" | "ConstructorNode" => Some(Def::Node(node)),
            "ConstantExpression" => match parent {
                Some(p) if self.kind(p) == "MethodCallExpression" => {
                    self.method_from_call(p)?.map(|c| c.def)
                }
                Some(p) if is_property_expression(self.kind(p)) => self.member_of_property(p)?,
                _ => None,
            },
            "VariableExpression" => self.accessed(node)?,
            "Parameter" | "FieldNode" | "PropertyNode" => Some(Def::Node(node)),
            _ => None,
        })
    }

    fn type_definition(&self, at: At) -> R<Option<Def>> {
        let Some(def) = self.get_definition(at, false)? else {
            return Ok(None);
        };
        let ty = match &def {
            Def::Node(n) => match self.kind(*n) {
                "MethodNode" | "ConstructorNode" => self.fact(*n, "returnType"),
                "VariableExpression" | "Parameter" | "FieldNode" | "PropertyNode" => {
                    self.fact(*n, "originType")
                }
                _ => return Ok(None),
            }
            .ok_or(Fallback(line!()))?
            .to_owned(),
            Def::Backing(p) => self
                .fact(*p, "originType")
                .ok_or(Fallback(line!()))?
                .to_owned(),
            Def::Unplaced(Unplaced::Method { ret, .. }) => ret.clone(),
            Def::Unplaced(Unplaced::Variable { origin, .. }) => origin.clone(),
            Def::Unplaced(Unplaced::Class { .. }) => return Ok(None),
            Def::Unindexed { origin, .. } => origin.clone(),
        };
        self.original_class(&ty, true)
    }

    /// `tryToResolveOriginalClassNode`: the workspace class of that name.
    fn original_class(&self, name: &str, strict: bool) -> R<Option<Def>> {
        // getClassNodes(): the visitor's classes only
        match self.workspace_class(name)?.filter(|c| !self.unindexed(*c)) {
            Some(c) => Ok(Some(Def::Node(c))),
            None if strict => Ok(None),
            None => Ok(Some(Def::Unplaced(Unplaced::Class {
                name: name.to_owned(),
            }))),
        }
    }

    /// The class node the visitor holds for a class name (`getClassNodes()`, which are the
    /// classes visited with the module as their parent).
    fn workspace_class(&self, name: &str) -> R<Option<At>> {
        if self.classes.borrow().is_none() {
            let mut map: HashMap<String, Vec<At>> = HashMap::new();
            for (file, f) in self.v.files.iter().enumerate() {
                for (idx, n) in f.nodes.iter().enumerate() {
                    if !is_class(&n.kind) {
                        continue;
                    }
                    let at = At { file, idx };
                    if matches!(self.parent(at), Some(p) if self.kind(p) == "ModuleNode") {
                        map.entry(self.class_name(at)).or_default().push(at);
                    }
                }
            }
            *self.classes.borrow_mut() = Some(map);
        }
        let found: Vec<At> = self
            .classes
            .borrow()
            .as_ref()
            .and_then(|m| m.get(name).cloned())
            .unwrap_or_default();
        match found.as_slice() {
            [] if self.linked.classes.contains(name) => {
                // compiled, but not in the index: the class node Java links
                let n = self.v.files.len();
                for (i, f) in self.linked.files.iter().enumerate() {
                    for (idx, node) in f.nodes.iter().enumerate() {
                        let top = matches!(node.parent, Some(Ok(p)) if f.nodes.get(p).is_some_and(|x| x.kind == "ModuleNode"));
                        if top
                            && is_class(&node.kind)
                            && self.class_name(At { file: n + i, idx }) == name
                        {
                            self.touch(n + i);
                            return Ok(Some(At { file: n + i, idx }));
                        }
                    }
                }
                Err(Fallback(line!()))
            }
            [] => Ok(None),
            [one] => {
                self.touch(one.file);
                Ok(Some(*one))
            }
            // which one wins depends on HashMap order over the files
            _ => Err(Fallback(line!())),
        }
    }

    /// The variable a `VariableExpression` is bound to.
    fn accessed(&self, at: At) -> R<Option<Def>> {
        let facts = &self.node(at).facts;
        let Some(accessed) = facts["accessed"].as_str() else {
            return Ok(None);
        };
        if accessed.starts_with("dynamic ") {
            return Ok(None);
        }
        let kind = accessed.split(' ').next().unwrap_or_default();
        let name = self.node(at).name.clone().unwrap_or_default();
        let Some(span) = facts["accessedSpan"].as_array() else {
            let origin = facts["originType"].as_str().unwrap_or(OBJECT).to_owned();
            let text = format!("{} {name}", name_without_package(&origin));
            if accessed != "Parameter it" {
                if self.node(at).line == -1 {
                    // a parameter of code Groovy generated: never a cursor's definition
                    return Ok(Some(Def::Unplaced(Unplaced::Variable {
                        origin,
                        text,
                        key: None,
                    })));
                }
                // a catch parameter (Groovy gives it no position): its catch block's
                let mut catches = vec![];
                let mut c = self.parent(at);
                while let Some(x) = c {
                    if self.kind(x) == "CatchStatement" {
                        catches.push(self.canon(x));
                    }
                    c = self.parent(x);
                }
                let key = match catches.as_slice() {
                    [one] => format!("catch {} {} {name}", one.file, one.idx),
                    // nested catches: which one declares it is not in the index
                    _ => String::new(),
                };
                return Ok(Some(Def::Unplaced(Unplaced::Variable {
                    origin,
                    text,
                    key: Some(key),
                })));
            }
            // the implicit `it` of a closure
            // each closure without parameters declares its own `it`
            let mut closure = self.parent(at);
            while let Some(c) = closure {
                if self.kind(c) == "ClosureExpression"
                    && self.node(c).facts["implicitIt"].as_bool() == Some(true)
                {
                    break;
                }
                closure = self.parent(c);
            }
            let key = Some(closure.map_or_else(String::new, |c| {
                let c = self.canon(c);
                format!("it {} {}", c.file, c.idx)
            }));
            return Ok(Some(Def::Unplaced(Unplaced::Variable {
                origin,
                text,
                key,
            })));
        };
        let span: Vec<i64> = span.iter().filter_map(Value::as_i64).collect();
        if kind == "FieldNode" {
            let owner = facts["accessedClass"].as_str().ok_or(Fallback(line!()))?;
            let class = self.workspace_class(owner)?.ok_or(Fallback(line!()))?;
            return self
                .declared_field(class, &name)?
                .ok_or(Fallback(line!()))
                .map(Some);
        }
        let file = &self.file(at).nodes;
        let found = file.iter().position(|n| {
            n.kind == kind
                && n.name.as_deref() == Some(name.as_str())
                && [n.line, n.column, n.last_line, n.last_column] == span[..]
        });
        match found {
            Some(idx) => Ok(Some(Def::Node(At { file: at.file, idx }))),
            None if kind == "Parameter" && span.len() == 4 => {
                let default_type = match facts["accessedHasDefault"].as_bool() {
                    Some(false) => None,
                    Some(true) => Some(
                        facts["accessedDefaultType"]
                            .as_str()
                            .ok_or(Fallback(line!()))?
                            .to_owned(),
                    ),
                    None => return Err(Fallback(line!())),
                };
                Ok(Some(Def::Unindexed {
                    default_type,
                    dynamic: facts["dynamic"].as_bool() == Some(true),
                    span: [span[0], span[1], span[2], span[3]],
                    origin: facts["originType"]
                        .as_str()
                        .ok_or(Fallback(line!()))?
                        .to_owned(),
                    name,
                }))
            }
            None => Err(Fallback(line!())),
        }
    }

    // --- getTypeOfNode

    fn type_of(&self, at: At) -> R<Option<String>> {
        let kind = self.kind(at).to_owned();
        let own = || -> R<Option<String>> {
            Ok(Some(
                self.fact(at, "type").ok_or(Fallback(line!()))?.to_owned(),
            ))
        };
        match kind.as_str() {
            "BinaryExpression" if self.node(at).name.as_deref() == Some("[") => {
                let left = self.child(at, 0).ok_or(Fallback(line!()))?;
                let lt = self.fact(left, "type").ok_or(Fallback(line!()))?;
                if let Some(component) = component_of(lt) {
                    return Ok(Some(component));
                }
                own()
            }
            "ClassExpression" | "ConstructorCallExpression" => own(),
            "MethodCallExpression" => match self.method_from_call(at)? {
                Some(c) => Ok(Some(c.ret)),
                None => own(),
            },
            k if is_property_expression(k) => match self.member_of_property(at)? {
                Some(def) => self.type_of_variable(&def),
                None => own(),
            },
            "VariableExpression" => {
                let name = self.node(at).name.clone().unwrap_or_default();
                if name == "this" {
                    let mut current = Some(at);
                    while let Some(c) = current {
                        if is_class(self.kind(c)) {
                            return Ok(Some(self.class_name(c)));
                        }
                        current = self.parent(c);
                    }
                } else if self.node(at).facts["dynamic"].as_bool() == Some(true)
                    && let Some(t) = self.inferred(at)?
                {
                    return Ok(Some(t));
                }
                Ok(Some(
                    self.fact(at, "originType")
                        .ok_or(Fallback(line!()))?
                        .to_owned(),
                ))
            }
            k if k.ends_with("Expression") => own(),
            _ => Ok(None),
        }
    }

    /// The dynamic variable's type from its declaration: the initial value, or the right side
    /// of its declaring expression.
    fn inferred(&self, use_at: At) -> R<Option<String>> {
        match self.accessed(use_at)? {
            Some(Def::Node(d)) => match self.kind(d) {
                "VariableExpression" => {
                    let Some(decl) = self.parent(d) else {
                        return Ok(None);
                    };
                    if self.kind(decl) != "DeclarationExpression" {
                        return Ok(None);
                    }
                    match self.children(decl).into_iter().find(|c| *c != d) {
                        Some(right) => self.type_of(right),
                        // `def x`: the right side is an EmptyExpression
                        None => Ok(Some(OBJECT.into())),
                    }
                }
                "Parameter" => match self.node(d).facts["hasDefault"].as_bool() {
                    Some(false) => Ok(None),
                    Some(true) => Ok(Some(
                        self.fact(d, "defaultType")
                            .ok_or(Fallback(line!()))?
                            .to_owned(),
                    )),
                    None => Err(Fallback(line!())),
                },
                "FieldNode" | "PropertyNode" => self.initial_type(d),
                _ => Ok(None),
            },
            Some(Def::Backing(p)) => self.initial_type(p),
            Some(Def::Unindexed { default_type, .. }) => Ok(default_type),
            _ => Ok(None),
        }
    }

    fn initial_type(&self, field: At) -> R<Option<String>> {
        match &self.node(field).facts["initial"] {
            Value::Null => Ok(None),
            Value::Number(i) => {
                let idx = i.as_u64().ok_or(Fallback(line!()))? as usize;
                self.type_of(At {
                    file: field.file,
                    idx,
                })
            }
            _ => Err(Fallback(line!())),
        }
    }

    /// `getTypeOfNode` of a property or field found through a property expression.
    fn type_of_variable(&self, def: &Def) -> R<Option<String>> {
        match def {
            Def::Node(at) | Def::Backing(at) => {
                if self.node(*at).facts["dynamic"].as_bool() == Some(true)
                    && let Some(t) = self.initial_type(*at)?
                {
                    return Ok(Some(t));
                }
                Ok(Some(
                    self.fact(*at, "originType")
                        .ok_or(Fallback(line!()))?
                        .to_owned(),
                ))
            }
            Def::Unplaced(Unplaced::Variable { origin, .. }) | Def::Unindexed { origin, .. } => {
                Ok(Some(origin.clone()))
            }
            Def::Unplaced(_) => Err(Fallback(line!())),
        }
    }

    // --- calls and members

    /// `getMethodFromCallExpression`: the best scored overload.
    fn method_from_call(&self, call: At) -> R<Option<Candidate>> {
        self.best_overload(call, -1)
    }

    /// `getMethodOverloadsFromCallExpression`, with the call's arguments node.
    fn overloads(&self, call: At) -> R<(Vec<Candidate>, Option<At>)> {
        Ok(match self.kind(call) {
            "MethodCallExpression" => {
                let name = self.node(call).name.clone().unwrap_or_default();
                if name.is_empty() {
                    return Err(Fallback(line!()));
                }
                let object = self.child(call, 0).ok_or(Fallback(line!()))?;
                let candidates = match self.type_of(object)? {
                    Some(t) => self.methods(&t, &name)?,
                    None => vec![],
                };
                (candidates, self.child(call, 2))
            }
            "ConstructorCallExpression" => {
                let t = self.fact(call, "type").ok_or(Fallback(line!()))?.to_owned();
                let mut candidates = self.constructors(&t)?;
                // `this(...)` / `super(...)`: ClassNode.THIS and SUPER are their own class nodes
                // for java.lang.Object, with their own constructor nodes
                if let Some(special) = self.fact(call, "special") {
                    for c in candidates.iter_mut() {
                        if let Def::Unplaced(Unplaced::Method { key: Some(key), .. }) = &mut c.def {
                            *key = format!("{special} {key}");
                        }
                    }
                }
                (candidates, self.child(call, 0))
            }
            _ => (vec![], None),
        })
    }

    /// `getMethodFromCallExpression(call, ast, argIndex)`: the best scored overload.
    fn best_overload(&self, call: At, arg_index: i64) -> R<Option<Candidate>> {
        // arguments that are not an argument list (named arguments) give null whatever the
        // overloads are: decide that before reading any class
        let own_arguments = match self.kind(call) {
            "MethodCallExpression" => self.child(call, 2),
            "ConstructorCallExpression" => self.child(call, 0),
            _ => None,
        };
        if own_arguments.is_some_and(|a| self.kind(a) != "ArgumentListExpression") {
            return Ok(None);
        }
        let (candidates, arguments) = self.overloads(call)?;
        if candidates.is_empty() {
            return Ok(None);
        }
        // A call's arguments are its own node unless they are Groovy's shared empty argument
        // list, whose recorded parent is the last call that used it.
        let arguments = match arguments {
            Some(a) if self.kind(a) != "ArgumentListExpression" => return Ok(None),
            Some(a) => self.children(a),
            None => vec![],
        };
        let args: Vec<String> = arguments
            .into_iter()
            .map(|a| {
                self.fact(a, "type")
                    .map(str::to_owned)
                    .ok_or(Fallback(line!()))
            })
            .collect::<R<_>>()?;
        let mut best: Option<(i64, Candidate)> = None;
        for c in candidates {
            let score = self.score(&c.params, &args, arg_index)?;
            // `Stream.max` keeps the earlier one on a tie
            if best.as_ref().is_none_or(|(b, _)| score > *b) {
                best = Some((score, c));
            }
        }
        Ok(best.map(|(_, c)| c))
    }

    /// `calculateArgumentsScore`: an argument index past the arguments counts as one more
    /// argument, of no type.
    fn score(&self, params: &[String], args: &[String], arg_index: i64) -> R<i64> {
        let mut score = 0;
        let mut count = args.len();
        if arg_index >= count as i64 {
            count = arg_index as usize + 1;
        }
        let min = params.len().min(count);
        if min == 0 && params.len() == count {
            score += 1;
        }
        for (i, param) in params.iter().enumerate().take(min) {
            score += match args.get(i) {
                Some(a) if same_type(a, param) => 1000,
                Some(a) if self.derived_from(a, param)? => 100,
                // a type that does not match, or an extra parameter
                _ => 1,
            };
        }
        Ok(score)
    }

    /// `ClassNode.isDerivedFrom`.
    fn derived_from(&self, this: &str, ty: &str) -> R<bool> {
        if this == "void" {
            return Ok(ty == "void");
        }
        if ty == OBJECT {
            return Ok(true);
        }
        if let (Some(a), Some(b)) = (component_of(this), component_of(ty))
            && b == OBJECT
            && !is_primitive(&a)
        {
            return Ok(true);
        }
        let mut node = Some(this.to_owned());
        let mut guard = 0;
        while let Some(n) = node {
            if same_type(ty, &n) {
                return Ok(true);
            }
            guard += 1;
            if guard > 64 {
                return Err(Fallback(line!()));
            }
            node = self.super_class(&n)?;
        }
        Ok(false)
    }

    /// The class a type name stands for.
    fn class(&self, name: &str) -> R<Class> {
        if let Some(c) = self.workspace_class(name)? {
            return Ok(Class::Workspace(c));
        }
        Ok(match self.types.external(name) {
            Some(f) => Class::External(f),
            None => Class::Unresolved,
        })
    }

    fn super_class(&self, name: &str) -> R<Option<String>> {
        if name == OBJECT || is_primitive(name) {
            return Ok(None);
        }
        if component_of(name).is_some() {
            return Ok(Some(OBJECT.into()));
        }
        Ok(match self.class(name)? {
            Class::Workspace(c) => self.fact(c, "super").map(str::to_owned),
            Class::External(f) => f.super_class.as_ref().map(|s| s.name.clone()),
            Class::Unresolved => Some(OBJECT.into()),
        })
    }

    /// `ClassNode.getMethods(name)`: declared ones, then up the superclass chain.
    fn methods(&self, ty: &str, name: &str) -> R<Vec<Candidate>> {
        let mut out = Vec::new();
        let mut current = Some(ty.to_owned());
        let mut guard = 0;
        while let Some(t) = current {
            guard += 1;
            if guard > 64 {
                return Err(Fallback(line!()));
            }
            if is_primitive(&t) {
                break;
            }
            // an array class node has no members of its own; its superclass is Object
            if component_of(&t).is_some() {
                current = Some(OBJECT.into());
                continue;
            }
            current = match self.class(&t)? {
                Class::Workspace(c) => {
                    self.hidden(c, name)?;
                    for m in self.children(c) {
                        if self.kind(m) == "MethodNode"
                            && self.node(m).name.as_deref() == Some(name)
                        {
                            out.push(self.candidate(m)?);
                        }
                    }
                    self.fact(c, "super").map(str::to_owned)
                }
                Class::External(facts) => {
                    for (i, m) in facts
                        .methods
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| m.name == name)
                    {
                        let ret = m
                            .return_type
                            .as_ref()
                            .map_or("void", |r| &r.name)
                            .to_owned();
                        out.push(Candidate {
                            def: Def::Unplaced(Unplaced::Method {
                                ret: ret.clone(),
                                text: external_method_text(m, &facts.name),
                                params: external_param_texts(m),
                                key: plain(&facts, m.modifiers)
                                    .then(|| format!("{}#{i}", facts.name)),
                            }),
                            params: m.parameters.iter().map(|p| p.ty.name.clone()).collect(),
                            ret,
                        });
                    }
                    facts.super_class.as_ref().map(|s| s.name.clone())
                }
                Class::Unresolved => Some(OBJECT.into()),
            };
        }
        Ok(out)
    }

    /// `ClassNode.getDeclaredConstructors()`.
    fn constructors(&self, ty: &str) -> R<Vec<Candidate>> {
        if is_primitive(ty) || component_of(ty).is_some() {
            return Err(Fallback(line!()));
        }
        match self.class(ty)? {
            Class::Workspace(c) => {
                self.hidden(c, "<init>")?;
                self.children(c)
                    .into_iter()
                    .filter(|m| self.kind(*m) == "ConstructorNode")
                    .map(|m| self.candidate(m))
                    .collect()
            }
            Class::External(facts) => Ok(facts
                .constructors
                .iter()
                .enumerate()
                .map(|(i, m)| Candidate {
                    def: Def::Unplaced(Unplaced::Method {
                        ret: "void".into(),
                        text: external_method_text(m, &facts.name),
                        params: external_param_texts(m),
                        key: plain(&facts, m.modifiers)
                            .then(|| format!("{}#<init>{i}", facts.name)),
                    }),
                    params: m.parameters.iter().map(|p| p.ty.name.clone()).collect(),
                    ret: "void".into(),
                })
                .collect()),
            Class::Unresolved => Ok(vec![]),
        }
    }

    /// Groovy generates some members as synthetic, so the index does not show them; a lookup
    /// that could find one is left to Java: the dispatchers of a class with inner classes
    /// (`this$dist$...`), the missing-member handlers of inner classes, enum bridge
    /// constructors.
    fn hidden(&self, class: At, member: &str) -> R<()> {
        let enum_class = self.node(class).modifiers & ACC_ENUM != 0;
        let generated = member.starts_with("this$")
            || member.starts_with('$')
            || member == "methodMissing"
            || member == "propertyMissing"
            || (member == "<init>" && enum_class);
        if generated {
            return Err(Fallback(line!()));
        }
        Ok(())
    }

    fn candidate(&self, m: At) -> R<Candidate> {
        let params = self
            .children(m)
            .into_iter()
            .filter(|p| self.kind(*p) == "Parameter")
            .map(|p| {
                self.fact(p, "paramType")
                    .map(str::to_owned)
                    .ok_or(Fallback(line!()))
            })
            .collect::<R<_>>()?;
        Ok(Candidate {
            def: Def::Node(m),
            params,
            ret: self
                .fact(m, "returnType")
                .ok_or(Fallback(line!()))?
                .to_owned(),
        })
    }

    /// `getPropertyFromExpression`, then `getFieldFromExpression`.
    fn member_of_property(&self, expr: At) -> R<Option<Def>> {
        let name = self.node(expr).name.clone().unwrap_or_default();
        if name.is_empty() {
            return Err(Fallback(line!()));
        }
        let object = self.child(expr, 0).ok_or(Fallback(line!()))?;
        let Some(t) = self.type_of(object)? else {
            return Ok(None);
        };
        // only source classes have properties
        if let Class::Workspace(c) = self.class(&t)? {
            let property = self.children(c).into_iter().find(|p| {
                self.kind(*p) == "PropertyNode" && self.node(*p).name.as_deref() == Some(&name)
            });
            if let Some(p) = property {
                return Ok(Some(Def::Node(p)));
            }
        }
        self.field(&t, &name)
    }

    /// `ClassNode.getField(name)`: declared, then up the superclass chain.
    fn field(&self, ty: &str, name: &str) -> R<Option<Def>> {
        let mut current = Some(ty.to_owned());
        let mut guard = 0;
        while let Some(t) = current {
            guard += 1;
            if guard > 64 {
                return Err(Fallback(line!()));
            }
            if is_primitive(&t) {
                return Ok(None);
            }
            if component_of(&t).is_some() {
                current = Some(OBJECT.into());
                continue;
            }
            current = match self.class(&t)? {
                Class::Workspace(c) => {
                    self.hidden(c, name)?;
                    if let Some(d) = self.declared_field(c, name)? {
                        return Ok(Some(d));
                    }
                    self.fact(c, "super").map(str::to_owned)
                }
                Class::External(facts) => {
                    if let Some(f) = facts.fields.iter().find(|f| f.name == name) {
                        return Ok(Some(Def::Unplaced(Unplaced::Variable {
                            key: plain(&facts, f.modifiers)
                                .then(|| format!("{}.{}", facts.name, f.name)),
                            origin: f.ty.name.clone(),
                            text: format!(
                                "{}{} {}",
                                field_modifiers(f.modifiers as i64),
                                f.ty.name_without_package,
                                f.name
                            ),
                        })));
                    }
                    facts.super_class.as_ref().map(|s| s.name.clone())
                }
                Class::Unresolved => Some(OBJECT.into()),
            };
        }
        Ok(None)
    }

    /// `getDeclaredField`: a field, or a property's backing field.
    fn declared_field(&self, class: At, name: &str) -> R<Option<Def>> {
        let members = self.children(class);
        let named = |kind: &str| {
            members
                .iter()
                .find(|m| self.kind(**m) == kind && self.node(**m).name.as_deref() == Some(name))
                .copied()
        };
        if let Some(f) = named("FieldNode") {
            return Ok(Some(Def::Node(f)));
        }
        Ok(named("PropertyNode").map(Def::Backing))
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

/// `ClassNode.getNameWithoutPackage()`.
fn name_without_package(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => name,
    }
}

/// `classToString`.
fn class_text(name: &str, modifiers: i64, synthetic_public: bool, sup: Option<&str>) -> String {
    let mut b = String::new();
    if let Some(i) = name.rfind('.').filter(|i| *i > 0) {
        b.push_str("package ");
        b.push_str(&name[..i]);
        b.push('\n');
    }
    if !synthetic_public {
        b.push_str("public ");
    }
    if modifiers & ACC_ABSTRACT != 0 {
        b.push_str("abstract ");
    }
    b.push_str(if modifiers & ACC_INTERFACE != 0 {
        "interface "
    } else if modifiers & ACC_ENUM != 0 {
        "enum "
    } else {
        "class "
    });
    b.push_str(name_without_package(name));
    if let Some(s) = sup.filter(|s| *s != OBJECT) {
        b.push_str(" extends ");
        b.push_str(name_without_package(s));
    }
    b
}

/// The modifiers `methodToString` prints.
fn method_modifiers(m: i64, synthetic_public: bool) -> String {
    let mut b = String::new();
    if m & ACC_PUBLIC != 0 {
        if !synthetic_public {
            b.push_str("public ");
        }
    } else if m & ACC_PROTECTED != 0 {
        b.push_str("protected ");
    } else if m & ACC_PRIVATE != 0 {
        b.push_str("private ");
    }
    if m & ACC_STATIC != 0 {
        b.push_str("static ");
    }
    if m & ACC_FINAL != 0 {
        b.push_str("final ");
    }
    b
}

/// The modifiers `variableToString` prints for a field.
fn field_modifiers(m: i64) -> String {
    let mut b = String::new();
    for (flag, word) in [
        (ACC_PUBLIC, "public "),
        (ACC_PROTECTED, "protected "),
        (ACC_PRIVATE, "private "),
        (ACC_FINAL, "final "),
        (ACC_STATIC, "static "),
    ] {
        if m & flag != 0 {
            b.push_str(word);
        }
    }
    b
}

/// `methodToString` / `constructorToString` of a class-path method.
fn external_method_text(m: &groovyls_classpath::groovy::MethodFacts, owner: &str) -> String {
    let params = external_param_texts(m).join(", ");
    match &m.return_type {
        None => format!("{owner}({params})"),
        Some(r) => format!(
            "{}{} {}({params})",
            method_modifiers(i64::from(m.modifiers), false),
            r.name_without_package,
            m.name
        ),
    }
}

const MAX_ITEMS: usize = 1000;
const KIND_METHOD: i64 = 2;
const KIND_FIELD: i64 = 5;
const KIND_VARIABLE: i64 = 6;
const KIND_CLASS: i64 = 7;
const KIND_INTERFACE: i64 = 8;
const KIND_MODULE: i64 = 9;
const KIND_ENUM: i64 = 13;

/// One completion request's state (`CompletionProvider`'s fields).
struct Completion<'n, 'a> {
    nav: &'n Nav<'a>,
    index: Option<&'n groovyls_classpath::ClassIndex>,
    pos: Pos,
    items: Vec<Value>,
    incomplete: bool,
}

/// A class's fields, methods, whether it is an interface, its interfaces and its superclass.
type ClassMembers = (Vec<Member>, Vec<Member>, bool, Vec<String>, Option<String>);

/// A member as completion lists it.
struct Member {
    name: String,
    is_static: bool,
    doc: Option<String>,
}

impl Completion<'_, '_> {
    /// `getMemberName`: the part of the name before the position, on the node's first line.
    fn member_name(&self, name: &str, start: Pos) -> String {
        if self.pos.0 == start.0 && self.pos.1 > start.1 {
            let length = (self.pos.1 - start.1) as usize;
            let units: Vec<u16> = name.encode_utf16().collect();
            if length > 0 && length <= units.len() {
                return String::from_utf16_lossy(&units[..length])
                    .trim_matches(|c: char| c <= ' ')
                    .to_owned();
            }
        }
        String::new()
    }

    fn item(&self, label: &str, kind: i64, doc: Option<&str>) -> R<Value> {
        let mut item = json!({"label": label, "kind": kind});
        if let Some(d) = doc {
            item["documentation"] = json!({"kind": "markdown", "value": groovydoc_markdown(d)?});
        }
        Ok(item)
    }

    fn add_property(&mut self, expr: At) -> R<()> {
        let nav = self.nav;
        let Some(property) = nav.child(expr, 1) else {
            return Err(Fallback(line!()));
        };
        let Some((start, _)) = range(nav.node(property)) else {
            return Ok(());
        };
        let name = nav.node(expr).name.clone().unwrap_or_default();
        if name.is_empty() {
            // getPropertyAsString() is null for a computed name
            return Err(Fallback(line!()));
        }
        let prefix = self.member_name(&name, start);
        let object = nav.child(expr, 0).ok_or(Fallback(line!()))?;
        self.add_expression(object, &prefix)
    }

    fn add_call(&mut self, call: At) -> R<()> {
        let nav = self.nav;
        let Some(method) = nav.child(call, 1) else {
            return Err(Fallback(line!()));
        };
        let Some((start, _)) = range(nav.node(method)) else {
            return Ok(());
        };
        let name = nav.node(call).name.clone().unwrap_or_default();
        if name.is_empty() {
            return Err(Fallback(line!()));
        }
        let prefix = self.member_name(&name, start);
        let object = nav.child(call, 0).ok_or(Fallback(line!()))?;
        self.add_expression(object, &prefix)
    }

    fn add_constructor_call(&mut self, call: At) -> R<()> {
        let nav = self.nav;
        let Some(span) = nav.node(call).facts["typeSpan"].as_array() else {
            return Ok(());
        };
        let span: Vec<i64> = span.iter().filter_map(Value::as_i64).collect();
        let Some(start) = span
            .first()
            .zip(span.get(1))
            .and_then(|(l, c)| position(*l, *c))
        else {
            return Ok(());
        };
        let ty = nav.fact(call, "type").ok_or(Fallback(line!()))?;
        let prefix = self.member_name(name_without_package(ty), start);
        let mut existing = HashSet::new();
        self.types(call, &prefix, &mut existing)
    }

    fn add_variable(&mut self, v: At) -> R<()> {
        let nav = self.nav;
        let Some((start, _)) = range(nav.node(v)) else {
            return Ok(());
        };
        let name = nav.node(v).name.clone().unwrap_or_default();
        let prefix = self.member_name(&name, start);
        self.scope(v, &prefix)
    }

    fn add_class_reference(&mut self, class: At) -> R<()> {
        let nav = self.nav;
        // a supertype reference: its parent is the class declaring it
        let Some(parent) = nav.parent(class).filter(|p| is_class(nav.kind(*p))) else {
            return Ok(());
        };
        let _ = parent;
        let Some((start, _)) = range(nav.node(class)) else {
            return Ok(());
        };
        // getUnresolvedName(): as written, unless resolution renamed it (ADR-024)
        let name = nav
            .fact(class, "unresolvedName")
            .ok_or(Fallback(line!()))?
            .to_owned();
        let prefix = self.member_name(&name, start);
        let mut existing = HashSet::new();
        self.types(class, &prefix, &mut existing)
    }

    /// `populateItemsFromImportNode`.
    fn add_import_items(&mut self, import: At) -> R<()> {
        let nav = self.nav;
        let Some((_, end)) = range(nav.node(import)) else {
            return Ok(());
        };
        // a star import has no type: Java throws
        let type_name = nav.fact(import, "importType").ok_or(Fallback(line!()))?;
        let start = (end.0, end.1 - type_name.encode_utf16().count() as i64);
        let text = self.member_name(type_name, start);
        let edit_range = json!({
            "end": {"character": end.1, "line": end.0},
            "start": {"character": start.1, "line": start.0},
        });
        // the lookup table never finds an import (ADR-022): no enclosing module, so no package
        // and no imports to leave out
        let module = self.enclosing_module(import);
        let (package, imports) = self.module_context(module);
        let mut items = Vec::new();
        for c in nav.class_nodes()? {
            let name = nav.class_name(c);
            let package_name = package_of(&name);
            if package_name.is_none_or(|p| p.is_empty() || Some(p) == package.as_deref()) {
                continue;
            }
            let simple = name_without_package(&name);
            if !name.starts_with(&text) && !simple.starts_with(&text) {
                continue;
            }
            if imports.contains(&name) {
                continue;
            }
            let mut item =
                self.item(&name, class_kind(nav.node(c).modifiers), nav.fact(c, "doc"))?;
            item["textEdit"] = json!({"range": edit_range, "newText": name});
            if simple.starts_with(&text) {
                item["sortText"] = json!(simple);
            }
            items.push(item);
        }
        let Some(index) = self.index else {
            self.items.extend(items);
            return Ok(());
        };
        for p in index.packages.iter().filter(|p| p.starts_with(&text)) {
            items.push(json!({
                "label": p, "kind": KIND_MODULE,
                "textEdit": {"range": edit_range, "newText": p},
            }));
        }
        for (name, e) in &index.classes {
            if e.package_name.is_empty() || Some(e.package_name.as_str()) == package.as_deref() {
                continue;
            }
            if !name.starts_with(&text) && !e.simple_name.starts_with(&text) {
                continue;
            }
            if imports.contains(name) {
                continue;
            }
            let mut item = json!({
                "label": name, "kind": index_kind(e),
                "textEdit": {"range": edit_range, "newText": name},
            });
            if e.simple_name.starts_with(&text) {
                item["sortText"] = json!(e.simple_name);
            }
            items.push(item);
        }
        self.items.extend(items);
        Ok(())
    }

    /// `populateItemsFromExpression`: fields, then methods, of the left side's type.
    fn add_expression(&mut self, left: At, prefix: &str) -> R<()> {
        let nav = self.nav;
        let mut existing = HashSet::new();
        let Some(ty) = nav.type_of(left)? else {
            return Ok(());
        };
        let statics = nav.kind(left) == "ClassExpression";
        let (fields, methods) = self.left_side_members(&ty, statics)?;
        // getPropertiesForLeftSideOfPropertyExpression always returns an empty list
        for f in fields {
            if f.name.starts_with(prefix) && existing.insert(f.name.clone()) {
                let item = self.item(&f.name, KIND_FIELD, f.doc.as_deref())?;
                self.items.push(item);
            }
        }
        for m in methods {
            if m.name.starts_with(prefix) && existing.insert(m.name.clone()) {
                let item = self.item(&m.name, KIND_METHOD, m.doc.as_deref())?;
                self.items.push(item);
            }
        }
        Ok(())
    }

    /// `getFieldsForLeftSideOfPropertyExpression` and `getMethodsForLeftSideOfPropertyExpression`:
    /// up the superclasses, or the interfaces of an interface.
    fn left_side_members(&self, ty: &str, statics: bool) -> R<(Vec<Member>, Vec<Member>)> {
        let nav = self.nav;
        let mut classes = vec![ty.to_owned()];
        let (mut fields, mut methods) = (Vec::new(), Vec::new());
        let mut i = 0;
        while i < classes.len() {
            if i > 200 {
                // a cycle: Java does not stop
                return Err(Fallback(line!()));
            }
            let current = classes[i].clone();
            i += 1;
            let (f, m, interface, interfaces, sup) = nav.members_of(&current)?;
            fields.extend(f.into_iter().filter(|x| x.is_static == statics));
            methods.extend(m.into_iter().filter(|x| x.is_static == statics));
            if interface {
                classes.extend(interfaces);
            } else if let Some(s) = sup {
                classes.push(s);
            }
        }
        Ok((fields, methods))
    }

    /// `populateItemsFromScope`: up the parents, a class's properties, fields and methods, a
    /// method's or block's declared variables; then the types.
    fn scope(&mut self, node: At, prefix: &str) -> R<()> {
        let nav = self.nav;
        let mut existing: HashSet<String> = HashSet::new();
        let mut current = Some(node);
        let mut guard = 0;
        while let Some(c) = current {
            guard += 1;
            if guard > 10_000 {
                return Err(Fallback(line!()));
            }
            let kind = nav.kind(c).to_owned();
            if is_class(&kind) {
                let properties: Vec<At> = nav
                    .children(c)
                    .into_iter()
                    .filter(|p| nav.kind(*p) == "PropertyNode")
                    .collect();
                for p in properties {
                    let name = nav.node(p).name.clone().unwrap_or_default();
                    if name.starts_with(prefix) && existing.insert(name.clone()) {
                        let item = self.item(&name, KIND_FIELD, nav.fact(p, "doc"))?;
                        self.items.push(item);
                    }
                }
                let (fields, methods) = nav.declared_members(c)?;
                for f in fields {
                    if f.name.starts_with(prefix) && existing.insert(f.name.clone()) {
                        let item = self.item(&f.name, KIND_FIELD, f.doc.as_deref())?;
                        self.items.push(item);
                    }
                }
                for m in methods {
                    if m.name.starts_with(prefix) && existing.insert(m.name.clone()) {
                        let item = self.item(&m.name, KIND_METHOD, m.doc.as_deref())?;
                        self.items.push(item);
                    }
                }
            } else if kind == "MethodNode" || kind == "ConstructorNode" || kind == "BlockStatement"
            {
                let names = nav.fact(c, "scope").unwrap_or_default().to_owned();
                for name in names.split(',').filter(|n| !n.is_empty()) {
                    if name.starts_with(prefix) && existing.insert(name.to_owned()) {
                        let item = self.item(name, KIND_VARIABLE, None)?;
                        self.items.push(item);
                    }
                }
            }
            current = nav.parent(c);
        }
        self.types(node, prefix, &mut existing)
    }

    fn enclosing_module(&self, node: At) -> Option<At> {
        let mut current = Some(node);
        while let Some(c) = current {
            if self.nav.kind(c) == "ModuleNode" {
                return Some(c);
            }
            current = self.nav.parent(c);
        }
        None
    }

    /// The module's package name (with Groovy's trailing dot) and its imports' class names.
    fn module_context(&self, module: Option<At>) -> (Option<String>, Vec<String>) {
        let Some(m) = module else {
            return (None, vec![]);
        };
        let nav = self.nav;
        let package = nav.fact(m, "package").map(str::to_owned);
        let imports = nav
            .regular_imports(m.file)
            .iter()
            .filter_map(|i| nav.fact(*i, "className").map(str::to_owned))
            .collect();
        (package, imports)
    }

    /// `findAddImportRange`: the line after the last import, or after the package.
    fn add_import_range(&self, module: Option<At>) -> Value {
        let nav = self.nav;
        let at = |p: Pos| json!({"end": {"character": p.1, "line": p.0}, "start": {"character": p.1, "line": p.0}});
        let Some(m) = module else {
            return at((0, 0));
        };
        let last = nav
            .regular_imports(m.file)
            .last()
            .and_then(|i| range(nav.node(*i)));
        let anchor = last.or_else(|| {
            let span: Vec<i64> = nav.node(m).facts["packageSpan"]
                .as_array()?
                .iter()
                .filter_map(Value::as_i64)
                .collect();
            let start = position(*span.first()?, *span.get(1)?)?;
            let end = position(*span.get(2)?, *span.get(3)?).unwrap_or(start);
            Some((start, end))
        });
        match anchor {
            Some((_, end)) => at((end.0 + 1, 0)),
            None => at((0, 0)),
        }
    }

    /// `populateTypes`: the workspace's classes, then the class index's, up to 1000 names.
    fn types(&mut self, node: At, prefix: &str, existing: &mut HashSet<String>) -> R<()> {
        let nav = self.nav;
        let module = self.enclosing_module(node);
        let edit_range = self.add_import_range(module);
        let (package, imports) = self.module_context(module);
        let add_import = |name: &str, package_name: Option<&str>| -> Option<Value> {
            let p = package_name?;
            if Some(p) == package.as_deref() || imports.iter().any(|i| i == name) {
                return None;
            }
            Some(json!([{"range": edit_range, "newText": format!("import {name}\n")}]))
        };
        let locals = nav.class_nodes()?;
        // getClassNodes() follows a HashMap over the files: the order decides only when names
        // repeat or the cap is reached among them
        let mut names: Vec<String> = locals.iter().map(|c| nav.class_name(*c)).collect();
        names.sort();
        names.dedup();
        if names.len() != locals.len() || existing.len() + locals.len() >= MAX_ITEMS {
            return Err(Fallback(line!()));
        }
        for c in locals {
            if self.incomplete {
                break;
            }
            let name = nav.class_name(c);
            let simple = name_without_package(&name);
            if !simple.starts_with(prefix) || !existing.insert(name.clone()) {
                continue;
            }
            let package_name = package_of(&name);
            let mut item = self.item(
                simple,
                class_kind(nav.node(c).modifiers),
                nav.fact(c, "doc"),
            )?;
            if let Some(p) = package_name {
                item["detail"] = json!(p);
            }
            if let Some(edits) = add_import(&name, package_name) {
                item["additionalTextEdits"] = edits;
            }
            self.items.push(item);
        }
        let Some(index) = self.index else {
            return Ok(());
        };
        for (name, e) in &index.classes {
            if self.incomplete {
                break;
            }
            if existing.len() >= MAX_ITEMS {
                self.incomplete = true;
                break;
            }
            if !e.simple_name.starts_with(prefix) || !existing.insert(name.clone()) {
                continue;
            }
            let mut item =
                json!({"label": e.simple_name, "detail": e.package_name, "kind": index_kind(e)});
            if let Some(edits) = add_import(name, Some(&e.package_name)) {
                item["additionalTextEdits"] = edits;
            }
            self.items.push(item);
        }
        Ok(())
    }
}

fn package_of(name: &str) -> Option<&str> {
    name.rfind('.').filter(|i| *i > 0).map(|i| &name[..i])
}

fn class_kind(modifiers: i64) -> i64 {
    if modifiers & ACC_INTERFACE != 0 {
        KIND_INTERFACE
    } else if modifiers & ACC_ENUM != 0 {
        KIND_ENUM
    } else {
        KIND_CLASS
    }
}

fn index_kind(e: &groovyls_classpath::index::IndexEntry) -> i64 {
    if e.is_interface {
        KIND_INTERFACE
    } else if e.is_enum {
        KIND_ENUM
    } else {
        KIND_CLASS
    }
}

/// Whether a class-path member is a plain node. A decompiled class's private members are
/// lazy proxies (`LazyMethodNode`, ...), whose `equals` is false even for themselves.
fn plain(facts: &groovyls_classpath::ClassFacts, modifiers: u32) -> bool {
    facts.kind == groovyls_classpath::NodeKind::Reflected || modifiers & 0x0002 == 0
}

/// `Ranges.getSubstring(text, range, 1)`: the node's text on its first line; empty when the
/// node spans lines (in UTF-16 units, as Java reads it; past the end Java reads `\u{FFFF}`).
fn node_text(text: &str, (start, end): (Pos, Pos)) -> R<Vec<u16>> {
    if end.0 != start.0 {
        return Ok(vec![]);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut i = 0usize;
    // BufferedReader.readLine: \n, \r and \r\n end a line
    for _ in 0..start.0.max(0) {
        while i < units.len() && units[i] != u16::from(b'\n') && units[i] != u16::from(b'\r') {
            i += 1;
        }
        if i < units.len() {
            if units[i] == u16::from(b'\r') && units.get(i + 1) == Some(&u16::from(b'\n')) {
                i += 1;
            }
            i += 1;
        }
    }
    let i = i + start.1.max(0) as usize;
    let count = (end.1 - start.1).max(0) as usize;
    Ok((i..i + count)
        .map(|k| units.get(k).copied().unwrap_or(0xFFFF))
        .collect())
}

fn is_word_unit(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn is_space_unit(u: u16) -> bool {
    matches!(u, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

/// Where `name` occurs as a whole word at `i` (`\bname\b`).
fn word_at(text: &[u16], name: &[u16], i: usize) -> bool {
    text.get(i..i + name.len()) == Some(name)
        && (i == 0 || !is_word_unit(text[i - 1]) || !is_word_unit(name[0]))
        && text
            .get(i + name.len())
            .is_none_or(|u| !is_word_unit(*u) || name.last().is_some_and(|l| !is_word_unit(*l)))
}

/// A name Java's regex reads literally (it is put in the pattern unquoted).
fn plain_name(name: &str) -> R<Vec<u16>> {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(Fallback(line!()));
    }
    Ok(name.encode_utf16().collect())
}

/// `\bname\b`: the first match.
fn word_range(text: &[u16], name: &str) -> R<Option<(i64, i64)>> {
    let name = plain_name(name)?;
    Ok((0..text.len())
        .find(|i| word_at(text, &name, *i))
        .map(|i| (i as i64, (i + name.len()) as i64)))
}

/// `\bname\b(?=\s*\()`: the first match; constructors (`<init>`) never match.
fn method_name_range(text: &[u16], name: &str) -> R<Option<(i64, i64)>> {
    if name == "<init>" {
        return Ok(None);
    }
    let name = plain_name(name)?;
    Ok((0..text.len())
        .find(|i| {
            word_at(text, &name, *i) && {
                let mut j = i + name.len();
                while j < text.len() && is_space_unit(text[j]) {
                    j += 1;
                }
                text.get(j) == Some(&u16::from(b'('))
            }
        })
        .map(|i| (i as i64, (i + name.len()) as i64)))
}

/// `(class\s+)name\b`: the name's range.
fn class_name_range(text: &[u16], name: &str) -> R<Option<(i64, i64)>> {
    if name.contains('$') {
        // `$` is an anchor in the pattern: it never matches
        return Ok(None);
    }
    let name = plain_name(name)?;
    let class: Vec<u16> = "class".encode_utf16().collect();
    for i in 0..text.len() {
        if text.get(i..i + 5) != Some(&class[..]) {
            continue;
        }
        let mut j = i + 5;
        if j >= text.len() || !is_space_unit(text[j]) {
            continue;
        }
        while j < text.len() && is_space_unit(text[j]) {
            j += 1;
        }
        let end = j + name.len();
        if text.get(j..end) == Some(&name[..]) && text.get(end).is_none_or(|u| !is_word_unit(*u)) {
            return Ok(Some((j as i64, end as i64)));
        }
    }
    Ok(None)
}

/// `variableToString` of a class-path method's parameters.
fn external_param_texts(m: &groovyls_classpath::groovy::MethodFacts) -> Vec<String> {
    m.parameters
        .iter()
        .map(|p| format!("{} {}", p.ty.name_without_package, p.name))
        .collect()
}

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

/// `GroovydocUtils.groovydocToMarkdownDescription`.
fn groovydoc_markdown(content: &str) -> R<String> {
    // String.split drops trailing empty strings
    let mut lines: Vec<String> = content.split('\n').map(str::to_owned).collect();
    while lines.last().is_some_and(String::is_empty) && lines.len() > 1 {
        lines.pop();
    }
    if lines.len() == 1 && lines[0].is_empty() && !content.is_empty() {
        // "\n" alone splits to nothing: Java fails on lines[0]
        return Err(Fallback(line!()));
    }
    let n = lines.len();
    if n == 1
        && let Some(c) = lines[0].find("*/")
    {
        lines[0].truncate(c);
    }
    let mut out = String::new();
    let first: String = lines[0].chars().skip(3).collect();
    append_doc_line(&mut out, &first)?;
    for line in lines.iter().take(n.saturating_sub(1)).skip(1) {
        if line.contains('@') {
            continue;
        }
        if let Some(star) = line.find('*') {
            append_doc_line(&mut out, &line[star + 1..])?;
        }
    }
    Ok(out.trim_matches(|c: char| c <= ' ').to_owned())
}

fn append_doc_line(out: &mut String, line: &str) -> R<()> {
    let line = reformat_doc_line(line)?;
    if !line.is_empty() {
        out.push_str(&line);
        out.push('\n');
    }
    Ok(())
}

/// `reformatLine`: Java's patterns with `\w` and `\s` spelled out as Java reads them (ASCII),
/// and the quote backreference as two alternatives.
fn reformat_doc_line(line: &str) -> R<String> {
    use regex::{NoExpand, Regex};
    use std::sync::OnceLock;
    const W: &str = "[A-Za-z0-9_]";
    const S: &str = "[ \\t\\n\\x0B\\x0C\\r]";
    static RES: OnceLock<Option<Vec<Regex>>> = OnceLock::new();
    let res = RES
        .get_or_init(|| {
            [
                format!("<({W}+)(?:{S}+{W}+(?::{W}+)?=(?:\"[^\"']*\"|'[^\"']*'))*{S}*(/?)>"),
                "<pre>".into(),
                "</pre>".into(),
                "</?(?:em|i)>".into(),
                "</?(?:strong|b)>".into(),
                "</?code>".into(),
                "<hr ?/>".into(),
                "<(?:p|ul|ol|dl|li|dt|table|tr|div|blockquote)>".into(),
                format!("<br{S}*/?>{S}*"),
                format!("</?{W}+/?>"),
            ]
            .iter()
            .map(|p| Regex::new(p).ok())
            .collect()
        })
        .as_ref()
        .ok_or(Fallback(line!()))?;
    let mut l = res[0].replace_all(line, "<$1$2>").into_owned();
    for (re, with) in res[1..].iter().zip([
        "\n\n```\n",
        "\n```\n",
        "_",
        "**",
        "`",
        "\n\n---\n\n",
        "\n\n",
        "  \n",
        "",
    ]) {
        l = re.replace_all(&l, NoExpand(with)).into_owned();
    }
    Ok(l)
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
