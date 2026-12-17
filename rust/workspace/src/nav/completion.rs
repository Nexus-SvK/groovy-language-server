//! `CompletionProvider`: members, scopes, types and imports (unit 11, ADR-024).

use super::*;

impl<'a> Nav<'a> {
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

    /// `getClassNodes()`: every class the visitor indexed with the module as its parent.
    pub(super) fn class_nodes(&self) -> R<Vec<At>> {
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
    pub(super) fn regular_imports(&self, file: usize) -> Vec<At> {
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
    pub(super) fn declared_members(&self, class: At) -> R<(Vec<Member>, Vec<Member>)> {
        let facts = &self.node(class).facts;
        let list = |key: &str| -> R<Vec<Member>> {
            facts[key]
                .as_array()
                .ok_or(Unanswered(line!()))?
                .iter()
                .map(|m| {
                    Ok(Member {
                        name: m["name"].as_str().ok_or(Unanswered(line!()))?.to_owned(),
                        is_static: m["static"].as_bool() == Some(true),
                        doc: m["doc"].as_str().map(str::to_owned),
                    })
                })
                .collect()
        };
        Ok((list("fields")?, list("methods")?))
    }

    /// A class's fields and methods, whether it is an interface, its interfaces and superclass.
    pub(super) fn members_of(&self, name: &str) -> R<ClassMembers> {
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
}

pub(super) const MAX_ITEMS: usize = 1000;

pub(super) const KIND_METHOD: i64 = 2;

pub(super) const KIND_FIELD: i64 = 5;

pub(super) const KIND_VARIABLE: i64 = 6;

pub(super) const KIND_CLASS: i64 = 7;

pub(super) const KIND_INTERFACE: i64 = 8;

pub(super) const KIND_MODULE: i64 = 9;

pub(super) const KIND_ENUM: i64 = 13;

/// One completion request's state (`CompletionProvider`'s fields).
pub(super) struct Completion<'n, 'a> {
    nav: &'n Nav<'a>,
    index: Option<&'n groovyls_classpath::ClassIndex>,
    pos: Pos,
    items: Vec<Value>,
    incomplete: bool,
}

/// A class's fields, methods, whether it is an interface, its interfaces and its superclass.
pub(super) type ClassMembers = (Vec<Member>, Vec<Member>, bool, Vec<String>, Option<String>);

/// A member as completion lists it.
pub(super) struct Member {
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
            return Err(Unanswered(line!()));
        };
        let Some((start, _)) = range(nav.node(property)) else {
            return Ok(());
        };
        let name = nav.node(expr).name.clone().unwrap_or_default();
        if name.is_empty() {
            // getPropertyAsString() is null for a computed name
            return Err(Unanswered(line!()));
        }
        let prefix = self.member_name(&name, start);
        let object = nav.child(expr, 0).ok_or(Unanswered(line!()))?;
        self.add_expression(object, &prefix)
    }

    fn add_call(&mut self, call: At) -> R<()> {
        let nav = self.nav;
        let Some(method) = nav.child(call, 1) else {
            return Err(Unanswered(line!()));
        };
        let Some((start, _)) = range(nav.node(method)) else {
            return Ok(());
        };
        let name = nav.node(call).name.clone().unwrap_or_default();
        if name.is_empty() {
            return Err(Unanswered(line!()));
        }
        let prefix = self.member_name(&name, start);
        let object = nav.child(call, 0).ok_or(Unanswered(line!()))?;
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
        let ty = nav.fact(call, "type").ok_or(Unanswered(line!()))?;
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
            .ok_or(Unanswered(line!()))?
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
        let type_name = nav.fact(import, "importType").ok_or(Unanswered(line!()))?;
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
                return Err(Unanswered(line!()));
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
                return Err(Unanswered(line!()));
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
            return Err(Unanswered(line!()));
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

pub(super) fn package_of(name: &str) -> Option<&str> {
    name.rfind('.').filter(|i| *i > 0).map(|i| &name[..i])
}

pub(super) fn class_kind(modifiers: i64) -> i64 {
    if modifiers & ACC_INTERFACE != 0 {
        KIND_INTERFACE
    } else if modifiers & ACC_ENUM != 0 {
        KIND_ENUM
    } else {
        KIND_CLASS
    }
}

pub(super) fn index_kind(e: &groovyls_classpath::index::IndexEntry) -> i64 {
    if e.is_interface {
        KIND_INTERFACE
    } else if e.is_enum {
        KIND_ENUM
    } else {
        KIND_CLASS
    }
}
