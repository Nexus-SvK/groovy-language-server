//! Port of the Java server's `ASTNodeVisitor` indexing: which nodes it records, in which order,
//! and which parent each one gets. The order follows Groovy's `ClassCodeVisitorSupport` and
//! `CodeVisitorSupport`; a node visited twice is listed twice, and its parent is the one from its
//! last visit, as with the Java `lookup` map.

use std::collections::HashMap;

use crate::ast::*;

/// One indexed node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The node's identity (address of the AST value and its kind), for attaching facts.
    pub key: Key,
    pub kind: &'static str,
    pub span: Span,
    pub name: Option<String>,
    pub parent: Parent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parent {
    None,
    /// Position of the parent in the index (its last occurrence).
    Index(usize),
    /// A synthetic node the visitor does not index, such as a property's backing field.
    Synthetic(&'static str),
}

/// Identity of a visited node: the address of the Rust value and its kind (a struct and its
/// first field can share an address).
pub type Key = (usize, &'static str);

struct Visit {
    kind: &'static str,
    span: Span,
    name: Option<String>,
    key: Key,
}

#[derive(Default)]
struct Indexer {
    visits: Vec<Visit>,
    parent_of: HashMap<Key, (Key, &'static str, bool)>,
    stack: Vec<(Key, &'static str, bool)>,
}

/// Addresses used for Groovy's shared singleton nodes (no Rust value lives at these). Both
/// singletons print an empty class name, so they need different addresses.
pub const EMPTY_STATEMENT: usize = 1;
pub const NO_ARGUMENTS: usize = 2;
pub const THIS_EXPRESSION: usize = 3;
pub const EMPTY_ARGUMENTS: usize = 4;
pub const NULL_CONSTANT: usize = 5;

fn key<T>(node: &T) -> usize {
    std::ptr::from_ref(node) as usize
}

impl Indexer {
    fn push(
        &mut self,
        addr: usize,
        kind: &'static str,
        span: Span,
        name: Option<String>,
        synthetic: bool,
    ) {
        let key = (addr, kind);
        if !synthetic {
            self.visits.push(Visit {
                kind,
                span,
                name,
                key,
            });
            if let Some(&top) = self.stack.last() {
                self.parent_of.insert(key, top);
            } else {
                self.parent_of.remove(&key);
            }
        }
        self.stack.push((key, kind, synthetic));
    }

    fn pop(&mut self) {
        self.stack.pop();
    }

    fn leaf(&mut self, addr: usize, kind: &'static str, span: Span, name: Option<String>) {
        self.push(addr, kind, span, name, false);
        self.pop();
    }

    fn module(&mut self, m: &Module) {
        self.push(key(m), "ModuleNode", Span::NONE, None, false);
        for c in &m.classes {
            self.class(c, m);
        }
        self.pop();
        // Observed with the Java server (Groovy 4.0.26): when the module has exactly one class,
        // `getParent` of its imports returns null; with more, it is the last class visited.
        if m.classes.len() == 1 {
            for list in [
                &m.imports,
                &m.star_imports,
                &m.static_imports,
                &m.static_star_imports,
            ] {
                for i in list {
                    self.parent_of.remove(&(key(i), "ImportNode"));
                }
            }
        }
    }

    fn class(&mut self, c: &ClassNode, m: &Module) {
        let kind = match c.kind {
            ClassKind::Class => "ClassNode",
            ClassKind::Inner => "InnerClassNode",
            ClassKind::EnumConstant => "EnumConstantClassNode",
        };
        self.push(key(c), kind, c.span, Some(c.name.clone()), false);
        if let Some(s) = &c.super_class
            && s.span.line != -1
        {
            self.leaf(key(s), "ClassNode", s.span, Some(s.name.clone()));
        }
        for i in &c.interfaces {
            if i.span.line != -1 {
                self.leaf(key(i), "ClassNode", i.span, Some(i.name.clone()));
            }
        }
        // ClassCodeVisitorSupport.visitClass: annotations, package, imports, contents,
        // object initializers.
        for v in &c.annotation_values {
            self.expr(v);
        }
        for list in [
            &m.imports,
            &m.star_imports,
            &m.static_imports,
            &m.static_star_imports,
        ] {
            for i in list {
                self.leaf(key(i), "ImportNode", i.span, Some(i.text.clone()));
            }
        }
        for p in &c.properties {
            self.push(key(p), "PropertyNode", p.span, Some(p.name.clone()), false);
            if let Some(e) = &p.initial {
                self.expr(e);
            }
            self.pop();
        }
        for f in &c.fields {
            self.push(
                key(f),
                "FieldNode",
                f.span,
                Some(f.name.clone()),
                f.synthetic,
            );
            if let Some(e) = backing_initial(f, c) {
                self.expr(e);
            }
            self.pop();
        }
        for m in &c.constructors {
            self.method(m, "ConstructorNode");
        }
        for m in &c.methods {
            self.method(m, "MethodNode");
        }
        for s in &c.object_initializers {
            self.statement(s);
        }
        self.pop();
    }

    fn method(&mut self, m: &MethodNode, kind: &'static str) {
        self.push(key(m), kind, m.span, Some(m.name.clone()), m.synthetic);
        for v in &m.annotation_values {
            self.expr(v);
        }
        // Parameter default values are not visited (observed at CONVERSION); the body is.
        if let Some(b) = &m.body {
            self.statement(b);
        }
        // ASTNodeVisitor then visits the parameters themselves.
        for p in &m.params {
            // Copies of one Groovy parameter share an identity.
            let addr = p
                .alias
                .as_ref()
                .map_or_else(|| key(p), |a| std::rc::Rc::as_ptr(a) as usize);
            self.leaf(addr, "Parameter", p.span, Some(p.name.clone()));
        }
        self.pop();
    }

    fn statement(&mut self, s: &Statement) {
        use StatementKind::*;
        // `EmptyStatement.INSTANCE` is one shared node: every empty statement has one identity.
        let addr = if matches!(s.kind, Empty) {
            EMPTY_STATEMENT
        } else {
            key(s)
        };
        self.push(addr, s.groovy_class(), s.span, None, false);
        match &s.kind {
            Block(list) => list.iter().for_each(|x| self.statement(x)),
            Expression(e) | Return(e) | Throw(e) => self.expr(e),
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
                collection, body, ..
            } => {
                self.expr(collection);
                self.statement(body);
            }
            While { boolean, body } => {
                self.expr(boolean);
                self.statement(body);
            }
            DoWhile { body, boolean } => {
                self.statement(body);
                self.expr(boolean);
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
                catches.iter().for_each(|c| self.statement(c));
                self.statement(finally);
            }
            Catch { body, .. } => self.statement(body.as_ref()),
            Switch {
                expr,
                cases,
                default,
            } => {
                self.expr(expr);
                cases.iter().for_each(|c| self.statement(c));
                self.statement(default);
            }
            Case { expr, body } => {
                self.expr(expr);
                self.statement(body);
            }
            Break | Continue | Empty => {}
        }
        self.pop();
    }

    fn expr(&mut self, e: &Expr) {
        use ExprKind::*;
        if let Shared(inner) = &e.kind {
            return self.expr(inner);
        }
        if matches!(e.kind, Empty) {
            return;
        }
        let name = match &e.kind {
            Constant { value } => Some(value.clone()),
            Variable { name } | GeneratedVariable { name, .. } => Some(name.clone()),
            This => Some("this".into()),
            GeneratedConstant { value, .. } => Some(value.clone()),
            NullConstant => Some("null".into()),
            // A call or property with a computed name (`this."$name"(args)`) has no name.
            MethodCall { name, .. } | Property { name, .. } if name.is_empty() => None,
            Class { type_name } | ConstructorCall { type_name, .. } | Cast { type_name, .. } => {
                Some(type_name.clone())
            }
            MethodCall { name, .. } | Property { name, .. } | Attribute { name, .. } => {
                Some(name.clone())
            }
            StaticMethodCall { method, .. } => Some(method.clone()),
            Binary { op, .. } | Declaration { op, .. } => Some(op.clone()),
            _ => None,
        };
        // `MethodCallExpression.NO_ARGUMENTS` is one shared node too.
        let addr = if matches!(e.kind, This) {
            THIS_EXPRESSION
        } else if matches!(e.kind, EmptyArguments) {
            EMPTY_ARGUMENTS
        } else if matches!(e.kind, NullConstant) {
            NULL_CONSTANT
        } else if matches!(e.kind, NoArguments) {
            NO_ARGUMENTS
        } else {
            key(e)
        };
        self.push(addr, e.groovy_class(), e.span, name, false);
        match &e.kind {
            MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                self.expr(object);
                self.expr(method);
                self.expr(arguments);
            }
            StaticMethodCall { arguments, .. } | ConstructorCall { arguments, .. } => {
                self.expr(arguments)
            }
            Binary { left, right, .. } | Declaration { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Property {
                object, property, ..
            }
            | Attribute {
                object, property, ..
            } => {
                self.expr(object);
                self.expr(property);
            }
            Ternary {
                boolean,
                then,
                otherwise,
            } => {
                self.expr(boolean);
                self.expr(then);
                self.expr(otherwise);
            }
            Elvis { value, otherwise } => {
                // ASTNodeVisitor pushes the node in visitShortTernaryExpression and again in
                // visitTernaryExpression, which the former calls.
                self.push(key(e), e.groovy_class(), e.span, None, false);
                self.push(key(&**value), "BooleanExpression", value.span, None, false);
                self.expr(value);
                self.pop();
                self.expr(value);
                self.expr(otherwise);
                self.pop();
            }
            Boolean(x) | Not(x) | Postfix(x) | Prefix(x) | UnaryMinus(x) | UnaryPlus(x)
            | BitwiseNegation(x) | Spread(x) | SpreadMap(x) => self.expr(x),
            Cast { expr, .. } => self.expr(expr),
            ArgumentList(list)
            | Tuple(list)
            | NamedArgumentList(list)
            | List(list)
            | Map(list)
            | ClosureList(list) => {
                list.iter().for_each(|x| self.expr(x));
            }
            Array { values, sizes, .. } => {
                values.iter().for_each(|x| self.expr(x));
                sizes.iter().for_each(|x| self.expr(x));
            }
            MapEntry { key: k, value } => {
                self.expr(k);
                match (&k.kind, &value.kind) {
                    // `*: m`: the key is `SpreadMapExpression(m)` and the value is `m` itself.
                    (SpreadMap(inner), Empty) => self.expr(inner),
                    _ => self.expr(value),
                }
            }
            Range { from, to } => {
                self.expr(from);
                self.expr(to);
            }
            MethodPointer { expr, method } | MethodReference { expr, method } => {
                self.expr(expr);
                self.expr(method);
            }
            GString { strings, values } => {
                strings.iter().for_each(|x| self.expr(x));
                values.iter().for_each(|x| self.expr(x));
            }
            // Parameter default values are not visited, as for methods.
            Closure { body, .. } | Lambda { body, .. } => self.statement(body),
            Constant { .. }
            | Variable { .. }
            | Class { .. }
            | Field { .. }
            | NoArguments
            | GeneratedVariable { .. }
            | GeneratedConstant { .. }
            | EmptyArguments
            | NullConstant
            | This
            | Shared(_)
            | Empty => {}
        }
        self.pop();
    }

    fn finish(self) -> Vec<Entry> {
        let mut last: HashMap<Key, usize> = HashMap::new();
        for (i, v) in self.visits.iter().enumerate() {
            last.insert(v.key, i);
        }
        self.visits
            .iter()
            .map(|v| Entry {
                key: v.key,
                kind: v.kind,
                span: v.span,
                name: v.name.clone(),
                parent: match self.parent_of.get(&v.key) {
                    None => Parent::None,
                    Some((k, kind, synthetic)) => match last.get(k) {
                        Some(&i) if !synthetic => Parent::Index(i),
                        _ => Parent::Synthetic(kind),
                    },
                },
            })
            .collect()
    }
}

/// A property's backing field shares the property's initial value; a real field has its own.
fn backing_initial<'a>(f: &'a FieldNode, c: &'a ClassNode) -> Option<&'a Expr> {
    if f.synthetic {
        c.properties
            .iter()
            .find(|p| p.name == f.name)
            .and_then(|p| p.initial.as_ref())
    } else {
        f.initial.as_ref()
    }
}

/// Indexes a module the way `ASTNodeVisitor.visitModule` does.
pub fn index(module: &Module) -> Vec<Entry> {
    let mut ix = Indexer::default();
    ix.module(module);
    ix.finish()
}
