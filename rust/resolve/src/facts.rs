//! Walks a module the way Groovy's `VariableScopeVisitor` and `ResolveVisitor` do: binds every
//! variable use, resolves every type, rewrites class names used as expressions into class
//! expressions, and records the facts the providers read for every node the index lists.

use std::collections::HashMap;

use groovyls_syntax::ast::*;
use groovyls_syntax::index::Key;
use serde_json::{Value, json};

use crate::types::*;
use crate::{CompileError, Facts};

/// Nothing to rewrite before the facts pass: rewrites happen during it (see [`facts`]).
pub fn rewrite(_m: &mut Module, _unit: &Unit) -> Vec<CompileError> {
    Vec::new()
}

struct MethodCtx {
    keyword: Option<String>,
    is_script: bool,
    anonymous_body: bool,
}

/// A declared variable a use can bind to.
#[derive(Debug, Clone)]
struct Var {
    name: String,
    /// The oracle's description: `Parameter a@2:13`, `VariableExpression x@3:12`, ...
    describe: String,
    origin: String,
    dynamic: bool,
    /// The type a use of it gets: a local's declared type boxed (its declaring expression's
    /// type), a field's or parameter's type as is.
    use_type: String,
    /// Where the declaration is, for navigation (not in the oracle): `accessedSpan` and, for a
    /// field, `accessedClass`.
    target: Value,
}

fn target(span: Span, owner: Option<&str>) -> Value {
    if span.line == -1 {
        return Value::Null;
    }
    let mut t = json!({"accessedSpan": [span.line, span.column, span.last_line, span.last_column]});
    if let Some(o) = owner {
        t["accessedClass"] = json!(o);
    }
    t
}

/// The index identity of an initial value (not in the oracle): its node's address.
fn initial_addr(e: Option<&Expr>) -> Value {
    match e {
        Some(Expr {
            kind: ExprKind::Shared(inner),
            ..
        }) => json!(std::rc::Rc::as_ptr(inner) as usize),
        Some(e) => json!(std::ptr::from_ref(e) as usize),
        None => Value::Null,
    }
}

/// A parameter's declaration: the visitor does not index every parameter (closures, loops).
fn param_target(p: &Parameter) -> Value {
    let mut t = target(p.span, None);
    if let Value::Object(m) = &mut t {
        m.insert("accessedHasDefault".into(), json!(p.default.is_some()));
        if let Some(t) = p.default.as_ref().and_then(literal_type) {
            m.insert("accessedDefaultType".into(), json!(t));
        }
    }
    t
}

/// A use's facts with its variable's declaration added.
fn with_target(mut facts: Value, target: &Value) -> Value {
    if let (Value::Object(f), Value::Object(t)) = (&mut facts, target) {
        f.extend(t.clone());
    }
    facts
}

#[derive(Default, Clone)]
struct Scope {
    vars: Vec<Var>,
}

struct Walker<'u, 'a> {
    unit: &'u Unit<'a>,
    module: usize,
    resolved: bool,
    class: Option<String>,
    is_script: bool,
    scopes: Vec<Scope>,
    facts: HashMap<Key, Facts>,
    errors: Vec<CompileError>,
    /// In code Groovy generated after resolution: no rewrites, types as given.
    late: bool,
    /// The scopes at each `new` of an anonymous class: its code sees the enclosing locals.
    anon_scopes: HashMap<String, Vec<Scope>>,
    /// Generic type parameters in scope (class, then method): name and first bound.
    placeholders: Vec<(String, Option<String>)>,
    /// StaticImportVisitor's state: the module's static imports, inside a closure, inside a
    /// static method, inside the arguments of `this(...)` or `super(...)`.
    imports: crate::statics::Imports,
    in_closure: bool,
    static_method: bool,
    special_call: bool,
}

fn key<T>(node: &T, kind: &'static str) -> Key {
    (std::ptr::from_ref(node) as usize, kind)
}

fn at(span: Span) -> String {
    if span.line == -1 {
        String::new()
    } else {
        format!("@{}:{}", span.line, span.column)
    }
}

const OBJECT: &str = "java.lang.Object";

/// Computes the facts of every node of a module. With `resolved` false (the compilation stopped
/// at CONVERSION), types keep their names as written and no variable is bound.
pub fn facts(
    m: &mut Module,
    module: usize,
    unit: &Unit,
    resolved: bool,
) -> (HashMap<Key, Facts>, Vec<CompileError>) {
    let mut w = Walker {
        unit,
        module,
        resolved,
        class: None,
        is_script: false,
        scopes: vec![],
        facts: HashMap::new(),
        errors: vec![],
        late: false,
        anon_scopes: HashMap::new(),
        placeholders: vec![],
        imports: crate::statics::Imports::of(m),
        in_closure: false,
        static_method: false,
        special_call: false,
    };
    for i in m.imports.iter() {
        w.import(i, false);
    }
    for i in m.star_imports.iter().chain(&m.static_star_imports) {
        w.import(i, true);
    }
    for i in &m.static_imports {
        w.import(i, false);
    }
    for c in m.classes.iter_mut() {
        w.class(c);
    }
    (w.facts, w.errors)
}

impl Walker<'_, '_> {
    /// Records a declaration's Groovydoc, when it has one.
    fn doc(&mut self, k: Key, meta: &Meta) {
        if let Some(d) = &meta.doc {
            self.put(k, json!({"doc": d}));
        }
    }

    fn put(&mut self, k: Key, f: Value) {
        if let Value::Object(map) = f {
            self.facts.entry(k).or_default().extend(map);
        }
    }

    /// Resolves a written type, or keeps it as written before resolution.
    fn ty(&self, written: &str) -> Ty {
        if self.late {
            return Ty::named(written);
        }
        if !self.resolved {
            return Ty::unresolved(written);
        }
        // A generic placeholder stands for its bound's erasure, or Object.
        if let Some((_, bound)) = self.placeholders.iter().rev().find(|(n, _)| n == written) {
            return match bound {
                Some(b) if b != written => {
                    let b = b.clone();
                    self.unit.resolve(&b, self.module, self.class.as_deref())
                }
                _ => Ty::object(),
            };
        }
        self.unit
            .resolve(written, self.module, self.class.as_deref())
    }

    fn ty_or_error(&mut self, written: &str, span: Span) -> Ty {
        let t = self.ty(written);
        if self.resolved && !t.found {
            self.errors.push(CompileError::syntax(
                &format!("unable to resolve class {written}\n"),
                span,
                false,
            ));
        }
        t
    }

    fn import(&mut self, i: &Import, star: bool) {
        // `import a.b.C as D`, `import static a.B.m`, `import a.b.*`
        let rest = i
            .text
            .trim_start_matches("import ")
            .trim_start_matches("static ");
        let class = rest.split(" as ").next().unwrap_or(rest);
        let class = if i.text.starts_with("import static ") && !star {
            class.rsplit_once('.').map_or(class, |(c, _)| c)
        } else {
            class
        };
        let value = if star && !i.text.starts_with("import static ") {
            Value::Null
        } else {
            let class = class.trim_end_matches(".*");
            json!(class)
        };
        self.put(
            key(i, "ImportNode"),
            json!({"importType": value, "className": value}),
        );
        // A class import that does not resolve is an error on the import (a star import that
        // does not resolve is ignored).
        if self.resolved && !star && !i.text.starts_with("import static ") {
            let class = class.split(" as ").next().unwrap_or(class);
            if self.unit.exists(class).is_none() {
                self.errors.push(CompileError::syntax(
                    &format!("unable to resolve class {class}\n"),
                    i.span,
                    false,
                ));
            }
        }
    }

    /// `getUnresolvedName()` of a supertype reference (completion, not in the oracle): the name
    /// as written, unless ResolveVisitor renamed it: a class of the same file found under the
    /// module's package, or (unknown here, `null`) a nested class found by turning `.` into `$`.
    fn unresolved_name(&self, written: &str, resolved: &Ty) -> Value {
        let ctx = &self.unit.modules[self.module];
        if !written.contains('.') && !ctx.package.is_empty() {
            let full = format!("{}{written}", ctx.package);
            if ctx.classes.contains(&full) {
                return json!(full);
            }
        }
        if written.contains('.') && resolved.name.contains('$') {
            return Value::Null;
        }
        json!(written)
    }

    fn class_modifiers(&self, c: &ClassNode) -> u32 {
        class_modifiers(&c.meta)
    }
}

/// The modifiers of a source class: as written, plus what its kind implies, public unless
/// private or protected.
fn class_modifiers(meta: &Meta) -> u32 {
    {
        let mut m = written_modifiers(meta);
        match meta.keyword.as_deref() {
            // A trait is not an interface yet at CANONICALIZATION, nor a record final.
            Some("interface") => m |= ACC_INTERFACE | ACC_ABSTRACT,
            Some("@interface") => m |= ACC_INTERFACE | ACC_ABSTRACT | ACC_ANNOTATION,
            Some("enum") => m |= ACC_ENUM | ACC_FINAL,
            _ => {}
        }
        if m & (ACC_PRIVATE | ACC_PROTECTED) == 0 {
            m |= ACC_PUBLIC;
        }
        m
    }
}

impl Walker<'_, '_> {
    /// Facts of a class node standing for `t` (a supertype reference).
    fn type_node_facts(&self, t: &Ty) -> Value {
        let (modifiers, sup, interfaces) = if let Some(src) =
            self.unit.classes.get(&t.name).filter(|_| self.resolved)
        {
            let interfaces: Vec<String> = src
                .interfaces_written
                .iter()
                .map(|i| self.unit.resolve(i, src.module, Some(&src.name)).name)
                .collect();
            (
                class_modifiers(&src.meta),
                Some(self.unit.super_of(src).name),
                interfaces.join(","),
            )
        } else if let Some(ext) = self.resolved.then(|| self.unit.external(&t.name)).flatten() {
            let interfaces: Vec<String> = ext.interfaces.iter().map(|i| i.name.clone()).collect();
            // java.lang.Object (and interfaces read by reflection) have no superclass
            let sup = ext.super_class.as_ref().map(|s| s.name.clone());
            (ext.modifiers, sup, interfaces.join(","))
        } else {
            (ACC_PUBLIC, Some(OBJECT.to_owned()), String::new())
        };
        json!({"resolved": t.name, "isResolved": t.is_resolved, "modifiers": modifiers, "super": sup, "interfaces": interfaces})
    }

    fn class(&mut self, c: &mut ClassNode) {
        // An anonymous class's code sees the locals around its `new`.
        let outer_scopes = std::mem::take(&mut self.scopes);
        if let Some(scopes) = self.anon_scopes.get(&c.name) {
            self.scopes = scopes.clone();
        }
        let saved = (self.class.replace(c.name.clone()), self.is_script);
        // StaticImportVisitor visits each class with a fresh state
        let saved_visitor = (
            std::mem::take(&mut self.in_closure),
            std::mem::take(&mut self.static_method),
            std::mem::take(&mut self.special_call),
        );
        let saved_placeholders =
            std::mem::replace(&mut self.placeholders, c.meta.type_params.clone());
        self.is_script = c.is_script;
        let kind = match c.kind {
            ClassKind::Class => "ClassNode",
            ClassKind::Inner => "InnerClassNode",
            ClassKind::EnumConstant => "EnumConstantClassNode",
        };
        let sup = if c.kind == ClassKind::EnumConstant {
            // An enum constant's class extends its enum.
            let outer = c.name.rfind('$').map_or("", |i| &c.name[..i]).to_owned();
            Ty {
                name: outer,
                is_resolved: false,
                found: true,
            }
        } else if c.is_script {
            Ty::named("groovy.lang.Script")
        } else if let Some(s) = c.super_class.as_ref().map(|s| s.name.clone()) {
            self.ty_or_error(&s, c.span)
        } else if c.meta.keyword.as_deref() == Some("enum") {
            Ty::named("java.lang.Enum")
        } else {
            Ty::object()
        };
        let written: Vec<String> = c.interfaces.iter().map(|i| i.name.clone()).collect();
        let span = c.span;
        let mut interfaces: Vec<Ty> = written.iter().map(|i| self.ty_or_error(i, span)).collect();
        if c.meta.keyword.as_deref() == Some("@interface") {
            interfaces.push(Ty::named("java.lang.annotation.Annotation"));
        }
        let names: Vec<String> = interfaces.iter().map(|t| t.name.clone()).collect();
        let mut modifiers = self.class_modifiers(c);
        if c.kind == ClassKind::EnumConstant {
            modifiers = ACC_ENUM | ACC_FINAL;
        } else if c.meta.keyword.as_deref() == Some("enum") {
            // An enum is final unless one of its constants has a body.
            let prefix = format!("{}$", c.name);
            let bodies = self
                .unit
                .classes
                .values()
                .any(|k| k.kind == ClassKind::EnumConstant && k.name.starts_with(&prefix));
            if bodies {
                modifiers &= !ACC_FINAL;
            }
        }
        // AstBuilder's class declarations; script, anonymous and enum constant classes are not
        let anonymous = c
            .name
            .rsplit('$')
            .next()
            .is_some_and(|l| !l.is_empty() && l.chars().all(|ch| ch.is_ascii_digit()))
            && c.name.contains('$');
        let declared = !c.is_script && c.kind != ClassKind::EnumConstant && !anonymous;
        let visibility = c
            .meta
            .modifiers
            .iter()
            .any(|m| matches!(m.as_str(), "public" | "private" | "protected"));
        self.doc(key(&*c, kind), &c.meta.clone());
        self.put(
            key(&*c, kind),
            json!({"resolved": c.name, "isResolved": false, "modifiers": modifiers,
                   "super": sup.name, "interfaces": names.join(","),
                   // declared without a visibility keyword (navigation, not in the oracle)
                   "syntheticPublic": declared && !visibility}),
        );
        // getFields() and getMethods(), synthetic members included (completion, not in the
        // oracle)
        let members = class_members(c);
        self.put(key(&*c, kind), members);
        // A supertype reference that resolves takes the resolved name.
        if let Some(s) = c.super_class.as_mut() {
            let unresolved = self.unresolved_name(&s.name, &sup);
            if sup.found {
                s.name = sup.name.clone();
            }
            let mut f = self.type_node_facts(&sup);
            f["unresolvedName"] = unresolved;
            self.put(key(&*s, "ClassNode"), f);
        }
        for (i, t) in c.interfaces.iter_mut().zip(&interfaces) {
            let unresolved = self.unresolved_name(&i.name, t);
            if t.found {
                i.name = t.name.clone();
            }
            let mut f = self.type_node_facts(t);
            f["unresolvedName"] = unresolved;
            self.put(key(&*i, "ClassNode"), f);
        }
        self.scopes.push(Scope::default());
        for v in c.annotation_values.iter_mut() {
            self.expr(v);
        }
        let record = c.meta.keyword.as_deref() == Some("record");
        // A record carries `@RecordType`, which the Java server cannot resolve (ADR-015).
        if record && self.resolved {
            self.errors.push(CompileError::syntax(
                "unable to resolve class groovy.transform.RecordType for annotation\n",
                Span::NONE,
                false,
            ));
        }
        for p in c.properties.iter_mut() {
            let t = p
                .meta
                .type_name
                .as_deref()
                .map_or_else(Ty::object, |n| self.ty_or_error(n, p.span));
            let mut mods =
                (written_modifiers(&p.meta) & !(ACC_PRIVATE | ACC_PROTECTED)) | ACC_PUBLIC;
            if record {
                mods |= ACC_FINAL;
            }
            self.put(
                key(&*p, "PropertyNode"),
                json!({"fieldType": t.name, "originType": t.name, "modifiers": mods,
                       "dynamic": p.meta.type_name.is_none(), "initialAddr": initial_addr(p.initial.as_ref())}),
            );
            self.doc(key(&*p, "PropertyNode"), &p.meta.clone());
            if let Some(e) = p.initial.as_mut() {
                self.expr(e);
            }
        }
        let class_name = c.name.clone();
        for f in c.fields.iter_mut() {
            if f.synthetic {
                continue;
            }
            if let Some(flags) = f.meta.flags {
                // Generated (`this$0`, captured-variable holders): types and modifiers as given.
                let origin = f
                    .meta
                    .type_name
                    .clone()
                    .unwrap_or_else(|| f.type_name.clone());
                self.put(
                    key(&*f, "FieldNode"),
                    json!({"fieldType": f.type_name, "originType": origin, "modifiers": flags}),
                );
                continue;
            }
            let t = if f.meta.type_name.is_some() || !f.type_name.is_empty() {
                let written = f
                    .meta
                    .type_name
                    .clone()
                    .unwrap_or_else(|| f.type_name.clone());
                self.ty_or_error(&written, f.span)
            } else {
                Ty::object()
            };
            let mut mods = written_modifiers(&f.meta);
            if f.span.line == -1
                || f.meta.modifiers.is_empty() && f.initial.is_none() && f.type_name == class_name
            {
                // enum constants and MIN_VALUE/MAX_VALUE
                mods = ACC_PUBLIC
                    | ACC_STATIC
                    | ACC_FINAL
                    | if f.span.line == -1 { 0 } else { ACC_ENUM };
            }
            let dynamic = f.meta.type_name.is_none() && f.type_name.is_empty();
            self.put(
                key(&*f, "FieldNode"),
                json!({"fieldType": t.name, "originType": t.name, "modifiers": mods,
                       "dynamic": dynamic, "initialAddr": initial_addr(f.initial.as_ref())}),
            );
            self.doc(key(&*f, "FieldNode"), &f.meta.clone());
            if let Some(e) = f.initial.as_mut() {
                self.expr(e);
            }
        }
        let ctx = MethodCtx {
            keyword: c.meta.keyword.clone(),
            is_script: c.is_script,
            // Members of an anonymous or enum constant body are synthetic-public without any
            // modifier.
            anonymous_body: c.kind == ClassKind::EnumConstant,
        };
        for m in c.constructors.iter_mut() {
            self.method(m, "ConstructorNode", &ctx);
        }
        for m in c.methods.iter_mut() {
            self.method(m, "MethodNode", &ctx);
        }
        for s in c.object_initializers.iter_mut() {
            self.statement(s);
        }
        self.scopes.pop();
        self.scopes = outer_scopes;
        self.placeholders = saved_placeholders;
        self.class = saved.0;
        self.is_script = saved.1;
        (self.in_closure, self.static_method, self.special_call) = saved_visitor;
    }

    fn param(&mut self, p: &Parameter) -> Var {
        let pkey = p.alias.as_ref().map_or_else(
            || key(p, "Parameter"),
            |a| (std::rc::Rc::as_ptr(a) as usize, "Parameter"),
        );
        if p.meta.flags.is_some() {
            // Generated with its types given: `paramType` is the type, `originType` the origin.
            let origin = p
                .meta
                .type_name
                .clone()
                .unwrap_or_else(|| p.type_name.clone());
            self.put(
                pkey,
                json!({"paramType": p.type_name, "originType": origin, "dynamic": false}),
            );
            return Var {
                name: p.name.clone(),
                describe: format!("Parameter {}{}", p.name, at(p.span)),
                use_type: origin.clone(),
                origin,
                dynamic: false,
                target: param_target(p),
            };
        }
        // Generated parameters carry their type in `type_name`; caught variables have no
        // position either but a written type.
        let generated = p.span.line == -1 && p.meta.type_name.is_none();
        let typed = p
            .meta
            .type_name
            .clone()
            .or_else(|| generated.then(|| p.type_name.clone()));
        let t = match &typed {
            // Parameters Groovy generates carry their resolved type already.
            Some(_) if generated => generated_param_type(&p.type_name),
            Some(n) => self.ty_or_error(n, p.span),
            None => Ty::object(),
        };
        self.put(
            pkey,
            json!({"paramType": t.name, "originType": t.name, "dynamic": typed.is_none(),
                   "hasDefault": p.default.is_some(),
                   "defaultType": p.default.as_ref().and_then(literal_type)}),
        );
        Var {
            name: p.name.clone(),
            describe: format!("Parameter {}{}", p.name, at(p.span)),
            use_type: t.name.clone(),
            origin: t.name,
            dynamic: typed.is_none(),
            target: param_target(p),
        }
    }

    fn method(&mut self, m: &mut MethodNode, kind: &'static str, ctx: &MethodCtx) {
        let placeholders_before = self.placeholders.len();
        self.placeholders.extend(m.meta.type_params.iter().cloned());
        let keyword = ctx.keyword.as_deref();
        let is_script = ctx.is_script;
        let ret = if m.is_constructor {
            Ty::named("void")
        } else {
            match m.meta.type_name.as_deref() {
                Some(t) => self.ty_or_error(t, m.span),
                None if m.span.line == -1 => generated_return(&m.name),
                None => Ty::object(),
            }
        };
        let mut mods = written_modifiers(&m.meta);
        let has_visibility =
            m.meta.flags.is_some() || mods & (ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED) != 0;
        if !has_visibility {
            mods |= ACC_PUBLIC;
        }
        if let Some(flags) = m.meta.flags {
            mods = flags;
        }
        // EnumVisitor makes an enum constructor without visibility private.
        let enum_ctor = m.is_constructor && keyword == Some("enum") && m.meta.flags.is_none();
        if enum_ctor && !has_visibility {
            mods = (mods & !ACC_PUBLIC) | ACC_PRIVATE;
        }
        let interface = matches!(keyword, Some("interface") | Some("@interface"));
        // Members of an annotation type are abstract, with or without a default.
        if keyword == Some("@interface")
            || (m.body.is_none() && !m.is_constructor && (interface || m.meta.has("abstract")))
        {
            mods |= ACC_ABSTRACT;
        }
        if is_script && m.name == "main" && m.span.line == -1 {
            mods |= ACC_STATIC;
        }
        let params: Vec<String> = m.params.iter().map(|p| p.name.clone()).collect();
        self.put(
            key(&*m, kind),
            // Groovy marks a method synthetic-public when it has modifiers (or `def`, or
            // annotations) but no visibility; a constructor whenever it has no visibility.
            json!({"returnType": ret.name, "modifiers": mods,
                   "syntheticPublic": !has_visibility && m.span.line != -1 && !enum_ctor
                       && (m.is_constructor || ctx.anonymous_body || !m.meta.modifiers.is_empty() || !m.meta.annotations.is_empty()),
                   "scope": params.join(",")}),
        );
        self.doc(key(&*m, kind), &m.meta.clone());
        for v in m.annotation_values.iter_mut() {
            self.expr(v);
        }
        let saved_late = std::mem::replace(&mut self.late, m.late);
        let saved_static = std::mem::replace(&mut self.static_method, mods & ACC_STATIC != 0);
        self.scopes.push(Scope::default());
        let vars: Vec<Var> = m.params.iter().map(|p| self.param(p)).collect();
        if let Some(s) = self.scopes.last_mut() {
            s.vars.extend(vars);
        }
        if let Some(b) = m.body.as_mut() {
            self.statement(b);
        }
        self.scopes.pop();
        self.late = saved_late;
        self.static_method = saved_static;
        self.placeholders.truncate(placeholders_before);
    }

    fn declare(&mut self, v: Var) {
        if let Some(s) = self.scopes.last_mut() {
            s.vars.push(v);
        }
    }

    fn statement(&mut self, s: &mut Statement) {
        use StatementKind::*;
        let block_key = key(&*s, "BlockStatement");
        match &mut s.kind {
            Block(list) => {
                self.scopes.push(Scope::default());
                for x in list {
                    self.statement(x);
                }
                let scope = self.scopes.pop().unwrap_or_default();
                let names: Vec<String> = scope.vars.iter().map(|v| v.name.clone()).collect();
                self.put(block_key, json!({"scope": names.join(",")}));
            }
            Expression(e) | Return(e) | Throw(e) => {
                self.expr(e);
            }
            If {
                boolean,
                then,
                otherwise,
            } => {
                self.expr(boolean);
                self.statement(then);
                self.statement(otherwise);
            }
            For {
                collection,
                body,
                variable,
            } => {
                self.scopes.push(Scope::default());
                self.expr(collection);
                if let Some(v) = variable {
                    let var = self.param(v);
                    self.declare(var);
                }
                self.statement(body);
                self.scopes.pop();
            }
            While { boolean, body } | DoWhile { body, boolean } => {
                self.expr(boolean);
                self.statement(body);
            }
            Assert { boolean, message } => {
                self.expr(boolean);
                self.expr(message);
            }
            Synchronized { expr, body } => {
                self.expr(expr);
                self.statement(body);
            }
            TryCatch {
                body,
                catches,
                finally,
            } => {
                self.statement(body);
                for c in catches {
                    self.statement(c);
                }
                self.statement(finally);
            }
            Catch { body, param } => {
                self.scopes.push(Scope::default());
                let var = self.param(param);
                self.declare(var);
                self.statement(body);
                self.scopes.pop();
            }
            Switch {
                expr,
                cases,
                default,
            } => {
                self.expr(expr);
                for c in cases {
                    self.statement(c);
                }
                self.statement(default);
            }
            Case { expr, body } => {
                self.expr(expr);
                self.statement(body);
            }
            Break | Continue | Empty => {}
        }
    }

    fn lookup(&self, name: &str) -> Option<Var> {
        for s in self.scopes.iter().rev() {
            if let Some(v) = s.vars.iter().rev().find(|v| v.name == name) {
                return Some(v.clone());
            }
        }
        // Class members (not in a script class): fields, then properties through their backing
        // field, up the superclass chain.
        if self.is_script {
            return None;
        }
        // Up the superclass chain of this class, then of each enclosing class (a non-static
        // inner class sees its outer class's fields).
        let mut enclosing = self.class.clone();
        while let Some(class_name) = enclosing {
            let mut current = Some(class_name.clone());
            while let Some(name_of_class) = current {
                let Some(src) = self.unit.classes.get(&name_of_class) else {
                    break;
                };
                if let Some((_, t, span)) = src.fields.iter().find(|(f, _, _)| f == name) {
                    let origin = t
                        .as_deref()
                        .map_or_else(|| OBJECT.to_owned(), |t| self.member_type(t, src));
                    return Some(Var {
                        name: name.into(),
                        describe: format!("FieldNode {name}{}", at(*span)),
                        use_type: origin.clone(),
                        origin,
                        dynamic: t.is_none(),
                        target: target(*span, Some(&name_of_class)),
                    });
                }
                let sup = self.unit.super_of(src);
                current = self
                    .unit
                    .classes
                    .contains_key(&sup.name)
                    .then_some(sup.name);
            }
            let inner = self
                .unit
                .classes
                .get(&class_name)
                .is_some_and(|c| c.kind == ClassKind::Inner && !c.meta.has("static"));
            enclosing = if inner {
                class_name.rfind('$').map(|i| class_name[..i].to_owned())
            } else {
                None
            };
        }
        None
    }

    /// A member's written type resolved in its class, generic placeholders standing for their
    /// bound.
    fn member_type(&self, written: &str, src: &SourceClass) -> String {
        match src.meta.type_params.iter().find(|(n, _)| n == written) {
            Some((_, Some(bound))) => self.unit.resolve(bound, src.module, Some(&src.name)).name,
            Some((_, None)) => OBJECT.to_owned(),
            None => self.unit.resolve(written, src.module, Some(&src.name)).name,
        }
    }

    /// Visits an expression, applies Groovy's rewrites to it, records its facts and returns its
    /// type name.
    fn expr(&mut self, e: &mut Expr) -> String {
        use ExprKind::*;
        let addr = std::ptr::from_ref(&*e) as usize;
        if let Shared(inner) = &e.kind {
            let inner = inner.clone();
            return self.shared(&inner);
        }
        if self.resolved && !self.late {
            self.rewrite(e);
        }
        let span = e.span;
        let mut to_static: Option<String> = None;
        let mut unmodelled = false;
        let ty: String = match &mut e.kind {
            Shared(_) | Empty => return OBJECT.into(),
            Constant { value } => constant_type(value, span),
            Variable { name } => {
                let name = name.clone();
                let facts = self.variable_use(&name);
                let t = facts["type"].as_str().unwrap_or(OBJECT).to_owned();
                self.put((addr, "VariableExpression"), facts);
                return t;
            }
            Declaration {
                left, right, meta, ..
            } => {
                self.expr(right);
                let meta = (**meta).clone();
                self.declaration_left(left, &meta);
                OBJECT.into()
            }
            Class { type_name } => {
                let t = self.ty(type_name);
                if t.found {
                    *type_name = t.name.clone();
                }
                t.name
            }
            ConstructorCall {
                type_name,
                arguments,
                special,
                type_span,
            } => {
                if type_span.line != -1 {
                    // where `getType()` is (completion, not in the oracle)
                    let t = [
                        type_span.line,
                        type_span.column,
                        type_span.last_line,
                        type_span.last_column,
                    ];
                    self.put((addr, "ConstructorCallExpression"), json!({"typeSpan": t}));
                }
                if let Some(s) = special {
                    // which of Groovy's special class nodes (navigation, not in the oracle)
                    self.put((addr, "ConstructorCallExpression"), json!({"special": s}));
                }
                let saved_special = std::mem::replace(&mut self.special_call, special.is_some());
                self.expr(arguments);
                self.special_call = saved_special;
                // `new T() { ... }`: the anonymous class's code sees the scopes here.
                let anonymous = type_name
                    .rsplit('$')
                    .next()
                    .is_some_and(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit()))
                    && type_name.contains('$');
                if anonymous {
                    self.anon_scopes
                        .insert(type_name.clone(), self.scopes.clone());
                }
                let t = self.ty_or_error(&type_name.clone(), span);
                if t.found {
                    *type_name = t.name.clone();
                }
                t.name
            }
            Cast { type_name, expr } => {
                self.expr(expr);
                let t = self.ty(type_name);
                if t.found {
                    *type_name = t.name.clone();
                }
                t.name
            }
            MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                // StaticImportVisitor rebuilds every call: the shared empty argument list becomes
                // a new tuple without position.
                if self.resolved && !self.late && matches!(arguments.kind, NoArguments) {
                    **arguments = Expr::new(Span::NONE, Tuple(vec![]));
                }
                self.expr(object);
                self.expr(method);
                self.expr(arguments);
                let implicit_this = matches!(&object.kind, Variable { name } if name == "this")
                    && object.span.last_line == -1;
                if self.resolved && !self.late && implicit_this {
                    let name = match &method.kind {
                        Constant { value } => value.strip_prefix("String:").map(str::to_owned),
                        _ => None,
                    };
                    // a computed name (a GString) is never rewritten
                    if let Some(name) = name {
                        match self.static_import_outcome(&name, arguments) {
                            crate::statics::Outcome::Static => to_static = Some(name),
                            crate::statics::Outcome::Unmodelled => unmodelled = true,
                            crate::statics::Outcome::Keep => {}
                        }
                    }
                }
                OBJECT.into()
            }
            StaticMethodCall { arguments, .. } => {
                self.expr(arguments);
                OBJECT.into()
            }
            Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
                OBJECT.into()
            }
            Property {
                object, property, ..
            }
            | Attribute {
                object, property, ..
            } => {
                self.expr(object);
                self.expr(property);
                OBJECT.into()
            }
            Ternary {
                boolean,
                then,
                otherwise,
            } => {
                self.expr(boolean);
                self.expr(then);
                self.expr(otherwise);
                OBJECT.into()
            }
            Elvis { value, otherwise } => {
                let k = key(&**value, "BooleanExpression");
                self.expr(value);
                self.put(k, json!({"type": "boolean"}));
                self.expr(otherwise);
                OBJECT.into()
            }
            Boolean(x) | Not(x) => {
                self.expr(x);
                "boolean".into()
            }
            BitwiseNegation(x) => {
                // `~"..."` is a Pattern.
                let t = self.expr(x);
                if t == "java.lang.String" || t == "groovy.lang.GString" {
                    "java.util.regex.Pattern".into()
                } else {
                    t
                }
            }
            Postfix(x) | Prefix(x) | UnaryMinus(x) | UnaryPlus(x) => self.expr(x),
            Spread(x) => {
                self.expr(x);
                // Resolution types a spread `Object[]`; generated code keeps `Object`.
                if self.late {
                    OBJECT.into()
                } else {
                    "[Ljava.lang.Object;".into()
                }
            }
            SpreadMap(x) => {
                self.expr(x);
                "java.util.Map".into()
            }
            ArgumentList(list) | Tuple(list) => {
                for x in list.iter_mut() {
                    self.expr(x);
                }
                OBJECT.into()
            }
            NamedArgumentList(list) | Map(list) => {
                for x in list.iter_mut() {
                    self.expr(x);
                }
                "java.util.Map".into()
            }
            List(list) | ClosureList(list) => {
                for x in list.iter_mut() {
                    self.expr(x);
                }
                "java.util.List".into()
            }
            Array {
                values,
                sizes,
                element,
                dims,
            } => {
                for x in values.iter_mut().chain(sizes.iter_mut()) {
                    self.expr(x);
                }
                let (element, dims) = (element.clone(), *dims);
                let t = self.ty(&element);
                (0..dims).fold(t.name, |n, _| array_name(&n, t.is_resolved))
            }
            MapEntry { key: k, value } => {
                self.expr(k);
                if !matches!(value.kind, Empty) {
                    self.expr(value);
                }
                OBJECT.into()
            }
            Range { from, to } => {
                self.expr(from);
                self.expr(to);
                "groovy.lang.Range".into()
            }
            MethodPointer { expr, method } | MethodReference { expr, method } => {
                self.expr(expr);
                self.expr(method);
                "groovy.lang.Closure".into()
            }
            GString { strings, values } => {
                for x in strings.iter_mut().chain(values.iter_mut()) {
                    self.expr(x);
                }
                "groovy.lang.GString".into()
            }
            Closure { params, body } | Lambda { params, body } => {
                self.scopes.push(Scope::default());
                let vars: Vec<Var> = params.iter().map(|p| self.param(p)).collect();
                let implicit = params.is_empty();
                if let Some(s) = self.scopes.last_mut() {
                    s.vars.extend(vars);
                    if implicit {
                        s.vars.push(Var {
                            name: "it".into(),
                            describe: "Parameter it".into(),
                            origin: OBJECT.into(),
                            dynamic: true,
                            use_type: OBJECT.into(),
                            target: Value::Null,
                        });
                    }
                }
                if implicit {
                    // the closure declares `it` (navigation, not in the oracle)
                    self.put((addr, "ClosureExpression"), json!({"implicitIt": true}));
                }
                let saved_closure = std::mem::replace(&mut self.in_closure, true);
                self.statement(body);
                self.in_closure = saved_closure;
                self.scopes.pop();
                "groovy.lang.Closure".into()
            }
            Field { ty, .. } => {
                let ty = ty.clone();
                self.ty(&ty).name
            }
            NoArguments => {
                self.put(
                    (groovyls_syntax::index::NO_ARGUMENTS, ""),
                    json!({"type": OBJECT}),
                );
                return OBJECT.into();
            }
            GeneratedConstant { ty, .. } => ty.clone(),
            GeneratedVariable {
                ty,
                origin,
                dynamic,
                accessed,
                ..
            } => {
                let f = json!({"type": ty, "originType": origin, "dynamic": dynamic, "accessed": accessed});
                let t = ty.clone();
                self.put((addr, "VariableExpression"), f);
                return t;
            }
            This => {
                let k = (
                    groovyls_syntax::index::THIS_EXPRESSION,
                    "VariableExpression",
                );
                self.put(k, json!({"type": OBJECT, "originType": OBJECT, "dynamic": true, "accessed": Value::Null}));
                return OBJECT.into();
            }
            NullConstant => {
                self.put(
                    (groovyls_syntax::index::NULL_CONSTANT, "ConstantExpression"),
                    json!({"type": OBJECT}),
                );
                return OBJECT.into();
            }
            EmptyArguments => {
                self.put(
                    (
                        groovyls_syntax::index::EMPTY_ARGUMENTS,
                        "ArgumentListExpression",
                    ),
                    json!({"type": OBJECT}),
                );
                return OBJECT.into();
            }
        };
        if let Some(method) = to_static
            && let MethodCall { arguments, .. } = std::mem::replace(&mut e.kind, Empty)
        {
            e.kind = StaticMethodCall { arguments, method };
        }
        let kind = e.groovy_class();
        self.put((addr, kind), json!({"type": ty}));
        if unmodelled {
            // a StaticImportVisitor rewrite the port does not make (navigation, not in the oracle)
            self.put((addr, kind), json!({"unmodelled": true}));
        }
        ty
    }

    /// What StaticImportVisitor does with the implicit-`this` call `name(arguments)`.
    fn static_import_outcome(&self, name: &str, arguments: &Expr) -> crate::statics::Outcome {
        let Some(class) = self.class.clone() else {
            return crate::statics::Outcome::Keep;
        };
        let list: Vec<&Expr> = match &arguments.kind {
            ExprKind::ArgumentList(l) | ExprKind::Tuple(l) => l.iter().collect(),
            _ => vec![arguments],
        };
        let args = list
            .iter()
            .map(|a| {
                let (addr, kind) = match &a.kind {
                    ExprKind::Shared(inner) => {
                        (std::rc::Rc::as_ptr(inner) as usize, inner.groovy_class())
                    }
                    _ => (std::ptr::from_ref(*a) as usize, a.groovy_class()),
                };
                let ty = self
                    .facts
                    .get(&(addr, kind))
                    .and_then(|f| f.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or(OBJECT)
                    .to_owned();
                (ty, matches!(a.kind, ExprKind::Spread(_)))
            })
            .collect();
        let statics = crate::statics::Statics {
            unit: self.unit,
            module: self.module,
        };
        statics.decide(
            &crate::statics::Call {
                class: &class,
                name,
                args,
                constant_name: true,
                static_method: self.static_method,
                special: self.special_call,
                in_closure: self.in_closure,
            },
            &self.imports,
        )
    }

    /// A node Groovy uses in several places (enum helpers' `ordinal`): its facts are those of a
    /// local variable use.
    fn shared(&mut self, inner: &std::rc::Rc<Expr>) -> String {
        let addr = std::rc::Rc::as_ptr(inner) as usize;
        match &inner.kind {
            ExprKind::Variable { name } => {
                let facts = self.variable_use(name);
                let t = facts["type"].as_str().unwrap_or(OBJECT).to_owned();
                self.put((addr, "VariableExpression"), facts);
                t
            }
            ExprKind::GeneratedVariable {
                ty,
                origin,
                dynamic,
                accessed,
                ..
            } => {
                self.put((addr, "VariableExpression"), json!({"type": ty, "originType": origin, "dynamic": dynamic, "accessed": accessed}));
                ty.clone()
            }
            ExprKind::Class { type_name } => {
                let t = self.ty(type_name).name;
                self.put((addr, "ClassExpression"), json!({"type": t}));
                t
            }
            _ => OBJECT.into(),
        }
    }

    /// Facts of a variable use: bound to a local, parameter or field, or dynamic.
    fn variable_use(&mut self, name: &str) -> Value {
        if name == "this" || name == "super" {
            return json!({"type": OBJECT, "originType": OBJECT, "dynamic": true, "accessed": Value::Null});
        }
        let var = if self.resolved {
            self.lookup(name)
        } else {
            None
        };
        match var {
            Some(v) => with_target(
                json!({"type": v.use_type, "originType": v.origin, "dynamic": v.dynamic, "accessed": v.describe}),
                &v.target,
            ),
            None if self.resolved => {
                json!({"type": OBJECT, "originType": OBJECT, "dynamic": true, "accessed": format!("dynamic {name}")})
            }
            None => {
                json!({"type": OBJECT, "originType": OBJECT, "dynamic": true, "accessed": Value::Null})
            }
        }
    }

    /// Groovy's rewrites before the facts: a class name used as a value becomes a class
    /// expression (`String`, `lib.FromDisk`), and calling a local variable `c(x)` becomes
    /// `c.call(x)`.
    fn rewrite(&mut self, e: &mut Expr) {
        match &mut e.kind {
            ExprKind::Variable { name } => {
                let starts_upper = name.chars().next().is_some_and(char::is_uppercase);
                if starts_upper && name != "this" && name != "super" && self.lookup(name).is_none()
                {
                    let t = self.ty(name);
                    if t.found {
                        e.kind = ExprKind::Class { type_name: t.name };
                    }
                }
            }
            ExprKind::Property { .. } => {
                if let Some(dotted) = dotted_name(e)
                    && dotted
                        .rsplit('.')
                        .next()
                        .is_some_and(|last| last.chars().next().is_some_and(char::is_uppercase))
                    && dotted
                        .split('.')
                        .next()
                        .is_some_and(|first| self.lookup(first).is_none())
                {
                    let t = self.ty(&dotted);
                    if t.found {
                        e.kind = ExprKind::Class { type_name: t.name };
                    }
                }
            }
            ExprKind::MethodCall {
                object,
                method,
                name,
                ..
            } => {
                let implicit_this = matches!(&object.kind, ExprKind::Variable { name } if name == "this")
                    && object.span.last_line == -1;
                if implicit_this && self.lookup_local(name).is_some() {
                    let span = method.span;
                    **object = Expr::new(span, ExprKind::Variable { name: name.clone() });
                    **method = Expr::new(
                        span,
                        ExprKind::Constant {
                            value: "String:call".into(),
                        },
                    );
                    *name = "call".into();
                }
            }
            _ => {}
        }
    }

    /// A local variable or parameter (not a class member) visible here.
    fn lookup_local(&self, name: &str) -> Option<Var> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.vars.iter().rev().find(|v| v.name == name).cloned())
    }

    /// The variable a declaration declares.
    fn declaration_left(&mut self, left: &mut Expr, meta: &Meta) {
        let kind = left.groovy_class();
        let addr = std::ptr::from_ref(&*left) as usize;
        let vars: Vec<&mut Expr> = match &mut left.kind {
            ExprKind::ArgumentList(list) | ExprKind::Tuple(list) => {
                self.put((addr, kind), json!({"type": OBJECT}));
                list.iter_mut().collect()
            }
            _ => vec![left],
        };
        for (i, v) in vars.into_iter().enumerate() {
            // A shared variable node (enum helpers' `ordinal`): declare it, keyed by the node.
            if let ExprKind::Shared(inner) = &v.kind
                && let ExprKind::Variable { name } = &inner.kind
            {
                let inner = inner.clone();
                let written = meta
                    .types
                    .get(i)
                    .cloned()
                    .flatten()
                    .or_else(|| meta.type_name.clone());
                let origin = written
                    .as_deref()
                    .map_or_else(|| OBJECT.to_owned(), |t| self.ty(t).name);
                let describe = format!("VariableExpression {name}{}", at(inner.span));
                let accessed = if self.resolved {
                    json!(describe)
                } else {
                    Value::Null
                };
                let addr = std::rc::Rc::as_ptr(&inner) as usize;
                let t = target(inner.span, None);
                self.put(
                    (addr, "VariableExpression"),
                    with_target(
                        json!({"type": wrapper(&origin), "originType": origin, "dynamic": written.is_none(), "accessed": accessed}),
                        &t,
                    ),
                );
                self.declare(Var {
                    name: name.clone(),
                    describe,
                    use_type: wrapper(&origin).to_owned(),
                    origin,
                    dynamic: written.is_none(),
                    target: t,
                });
                continue;
            }
            let ExprKind::Variable { name } = &v.kind else {
                self.expr(v);
                continue;
            };
            let name = name.clone();
            let written = meta
                .types
                .get(i)
                .cloned()
                .flatten()
                .or_else(|| meta.type_name.clone());
            let origin = match &written {
                Some(t) => self.ty_or_error(t, v.span).name,
                None => OBJECT.into(),
            };
            let dynamic = written.is_none();
            let describe = format!("VariableExpression {name}{}", at(v.span));
            let accessed = if self.resolved {
                json!(describe)
            } else {
                Value::Null
            };
            let t = target(v.span, None);
            self.put(
                key(&*v, "VariableExpression"),
                with_target(
                    json!({"type": wrapper(&origin), "originType": origin, "dynamic": dynamic, "accessed": accessed}),
                    &t,
                ),
            );
            self.declare(Var {
                name,
                describe,
                use_type: wrapper(&origin).to_owned(),
                origin,
                dynamic,
                target: t,
            });
        }
    }
}

/// A class's `getFields()` and `getMethods()` (constructors apart) with what completion shows:
/// name, static, Groovydoc. A property's backing field is static with it and has its Groovydoc.
fn class_members(c: &ClassNode) -> Value {
    let flags_static =
        |meta: &Meta| meta.has("static") || meta.flags.unwrap_or(0) & ACC_STATIC != 0;
    let is_enum = c.meta.keyword.as_deref() == Some("enum");
    // EnumVisitor's members carry no modifiers here: its constants and helpers are static, but
    // next() and previous()
    let enum_static_field = |f: &FieldNode| {
        is_enum
            && (matches!(f.name.as_str(), "MIN_VALUE" | "MAX_VALUE" | "$VALUES")
                || (f.meta.modifiers.is_empty() && f.initial.is_none() && f.type_name == c.name))
    };
    let enum_static_method = |m: &MethodNode| {
        is_enum && matches!(m.name.as_str(), "values" | "valueOf" | "$INIT" | "<clinit>")
    };
    let fields: Vec<Value> = c
        .fields
        .iter()
        .map(|f| {
            let property = c.properties.iter().find(|p| p.name == f.name);
            let is_static = flags_static(&f.meta)
                || enum_static_field(f)
                || property.is_some_and(|p| p.meta.has("static"));
            let doc = f
                .meta
                .doc
                .clone()
                .or_else(|| property.and_then(|p| p.meta.doc.clone()));
            json!({"name": f.name, "static": is_static, "doc": doc})
        })
        .collect();
    let methods: Vec<Value> = c
        .methods
        .iter()
        .filter(|m| !m.is_constructor)
        .map(|m| {
            let is_static = flags_static(&m.meta) || enum_static_method(m) || m.name == "<clinit>";
            json!({"name": m.name, "static": is_static, "doc": m.meta.doc})
        })
        .collect();
    json!({"fields": fields, "methods": methods})
}

/// `getType()` of a default value that is a literal (navigation, not in the oracle); `None` for
/// the others, whose type needs the providers' inference.
fn literal_type(e: &Expr) -> Option<String> {
    Some(match &e.kind {
        ExprKind::Constant { value } => constant_type(value, e.span),
        ExprKind::NullConstant => OBJECT.into(),
        ExprKind::List(_) => "java.util.List".into(),
        ExprKind::Map(_) => "java.util.Map".into(),
        ExprKind::GString { .. } => "groovy.lang.GString".into(),
        ExprKind::Closure { .. } => "groovy.lang.Closure".into(),
        _ => return None,
    })
}

fn constant_type(value: &str, span: Span) -> String {
    let class = value.split(':').next().unwrap_or_default();
    match class {
        "String" => "java.lang.String".into(),
        // Integer literals in source keep the primitive type; generated ones are boxed.
        "Integer" if span.line == -1 => "java.lang.Integer".into(),
        "Integer" => "int".into(),
        "Long" => "long".into(),
        "Boolean" => "boolean".into(),
        "Double" => "double".into(),
        "Float" => "float".into(),
        "BigDecimal" => "java.math.BigDecimal".into(),
        "BigInteger" => "java.math.BigInteger".into(),
        "Character" => "char".into(),
        _ => OBJECT.into(),
    }
}

/// Types of the parameters Groovy generates (script constructors and main, enum helpers).
fn generated_param_type(written: &str) -> Ty {
    match written {
        "java.lang.String[]" => Ty::named("[Ljava.lang.String;"),
        other => Ty::named(other),
    }
}

fn generated_return(name: &str) -> Ty {
    match name {
        "main" | "<clinit>" => Ty::named("void"),
        _ => Ty::object(),
    }
}

/// `a.b.C` for a property chain of plain names, if it is one.
fn dotted_name(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Variable { name } if name != "this" && name != "super" => Some(name.clone()),
        ExprKind::Property { object, name, .. } => Some(format!("{}.{name}", dotted_name(object)?)),
        _ => None,
    }
}
