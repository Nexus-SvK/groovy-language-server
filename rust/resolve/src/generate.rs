//! The members Groovy generates after resolution, ported from Groovy 4.0.26:
//! `InnerClassVisitor` (SEMANTIC_ANALYSIS), `InnerClassCompletionVisitor` and
//! `EnumCompletionVisitor` (CANONICALIZATION), with `InnerClassVisitorHelper` and
//! `TupleConstructorASTTransformation.addSpecialMapConstructors`.
//!
//! None of these nodes has a source position. Generated code is marked `late` so the facts pass
//! applies no resolution rewrites to it; variables in it carry their type and target
//! (`GeneratedVariable`), as Groovy builds them after scope analysis.

use std::rc::Rc;

use groovyls_syntax::ast::*;

use crate::types::{Unit, wrapper};

const OBJECT: &str = "java.lang.Object";
const STRING: &str = "java.lang.String";
const OBJECT_ARRAY: &str = "[Ljava.lang.Object;";
const ACC_PUBLIC: u32 = 0x0001;
const ACC_PRIVATE: u32 = 0x0002;
const ACC_STATIC: u32 = 0x0008;
const ACC_FINAL: u32 = 0x0010;
const ACC_SYNTHETIC: u32 = 0x1000;

fn none() -> Span {
    Span::NONE
}

fn bx(e: Expr) -> Box<Expr> {
    Box::new(e)
}

fn ex(kind: ExprKind) -> Expr {
    Expr::new(none(), kind)
}

fn st(kind: StatementKind) -> Statement {
    Statement::new(none(), kind)
}

fn stmt(e: Expr) -> Statement {
    st(StatementKind::Expression(e))
}

fn ret(e: Expr) -> Statement {
    st(StatementKind::Return(e))
}

fn block(list: Vec<Statement>) -> Statement {
    st(StatementKind::Block(list))
}

fn konst(value: &str) -> Expr {
    ex(ExprKind::Constant {
        value: value.into(),
    })
}

/// `constX(n, true)`: an int constant that keeps the primitive type.
fn int_const(n: i32) -> Expr {
    ex(ExprKind::GeneratedConstant {
        value: format!("Integer:{n}"),
        ty: "int".into(),
    })
}

/// A generated parameter with an explicit type (`flags` marks the types as given).
fn param(name: &str, ty: &str) -> Parameter {
    param_with_origin(name, ty, ty)
}

fn param_with_origin(name: &str, ty: &str, origin: &str) -> Parameter {
    Parameter {
        meta: Meta {
            type_name: Some(origin.into()),
            flags: Some(0),
            ..Meta::default()
        },
        span: none(),
        name: name.into(),
        type_name: ty.into(),
        default: None,
        alias: None,
    }
}

/// `varX(p)`: a variable bound to a generated parameter.
fn var_of(p: &Parameter) -> Expr {
    let origin = p
        .meta
        .type_name
        .clone()
        .unwrap_or_else(|| p.type_name.clone());
    ex(ExprKind::GeneratedVariable {
        name: p.name.clone(),
        ty: origin.clone(),
        origin,
        dynamic: false,
        accessed: Some(format!("Parameter {}{}", p.name, at(p.span))),
    })
}

/// `varX(p)` for a parameter written in source: its type resolved.
fn var_of_written(p: &Parameter, origin: &str) -> Expr {
    ex(ExprKind::GeneratedVariable {
        name: p.name.clone(),
        ty: origin.to_owned(),
        origin: origin.to_owned(),
        dynamic: p.meta.type_name.is_none(),
        accessed: Some(format!("Parameter {}{}", p.name, at(p.span))),
    })
}

/// `varX("this")`: a fresh, unbound `this`.
fn this_var() -> Expr {
    ex(ExprKind::GeneratedVariable {
        name: "this".into(),
        ty: OBJECT.into(),
        origin: OBJECT.into(),
        dynamic: true,
        accessed: None,
    })
}

fn class_x(name: &str) -> Expr {
    ex(ExprKind::Class {
        type_name: name.into(),
    })
}

fn shared(e: Expr) -> impl Fn() -> Expr {
    let rc = Rc::new(e);
    move || ex(ExprKind::Shared(Rc::clone(&rc)))
}

fn call(object: Expr, method: Expr, arguments: Expr, name: &str) -> Expr {
    ex(ExprKind::MethodCall {
        object: bx(object),
        method: bx(method),
        arguments: bx(arguments),
        name: name.into(),
    })
}

fn tuple(list: Vec<Expr>) -> Expr {
    ex(ExprKind::Tuple(list))
}

fn args(list: Vec<Expr>) -> Expr {
    ex(ExprKind::ArgumentList(list))
}

fn binary(op: &str, left: Expr, right: Expr) -> Expr {
    ex(ExprKind::Binary {
        op: op.into(),
        left: bx(left),
        right: bx(right),
    })
}

fn boolean(e: Expr) -> Expr {
    ex(ExprKind::Boolean(bx(e)))
}

fn if_s(cond: Expr, then: Statement) -> Statement {
    st(StatementKind::If {
        boolean: cond,
        then: Box::new(then),
        otherwise: Box::new(Statement::empty()),
    })
}

fn property(object: Expr, property: Expr, name: &str) -> Expr {
    ex(ExprKind::Property {
        object: bx(object),
        property: bx(property),
        name: name.into(),
    })
}

fn ctor_call(type_name: &str, arguments: Expr) -> Expr {
    ex(ExprKind::ConstructorCall {
        type_name: type_name.into(),
        arguments: bx(arguments),
        special: None,
        type_span: Span::NONE,
    })
}

fn field_x(name: &str, ty: &str) -> Expr {
    ex(ExprKind::Field {
        name: name.into(),
        ty: ty.into(),
    })
}

/// `"$name"` built from the `name` parameter (`InnerClassVisitorHelper.dynName`).
fn dyn_name(p: &Parameter) -> Expr {
    ex(ExprKind::GString {
        strings: vec![konst("String:"), konst("String:")],
        values: vec![var_of(p)],
    })
}

fn cast(ty: &str, e: Expr) -> Expr {
    ex(ExprKind::Cast {
        type_name: ty.into(),
        expr: bx(e),
    })
}

/// `setMethodDispatcherCode`: call `target."$name"(args)` unpacking an `Object[]`.
fn method_dispatcher(target: &dyn Fn() -> Expr, name: &Parameter, a: &Parameter) -> Vec<Statement> {
    let not_array = ex(ExprKind::Not(bx(boolean(binary(
        "instanceof",
        var_of(a),
        class_x(OBJECT_ARRAY),
    )))));
    let one = boolean(binary(
        "==",
        property(
            cast(OBJECT_ARRAY, var_of(a)),
            konst("String:length"),
            "length",
        ),
        int_const(1),
    ));
    vec![
        if_s(
            not_array,
            ret(call(target(), dyn_name(name), tuple(vec![var_of(a)]), "")),
        ),
        if_s(
            one,
            ret(call(
                target(),
                dyn_name(name),
                tuple(vec![binary(
                    "[",
                    cast(OBJECT_ARRAY, var_of(a)),
                    int_const(0),
                )]),
                "",
            )),
        ),
        ret(call(
            target(),
            dyn_name(name),
            tuple(vec![ex(ExprKind::Spread(bx(var_of(a))))]),
            "",
        )),
    ]
}

/// `setPropertySetterDispatcher`: `target."$name" = value`.
fn property_setter(
    target: &dyn Fn() -> Expr,
    name: &Parameter,
    value: &Parameter,
) -> Vec<Statement> {
    vec![stmt(binary(
        "=",
        property(target(), dyn_name(name), ""),
        var_of(value),
    ))]
}

/// `setPropertyGetterDispatcher`: `return target."$name"`.
fn property_getter(target: &dyn Fn() -> Expr, name: &Parameter) -> Vec<Statement> {
    vec![ret(property(target(), dyn_name(name), ""))]
}

fn method(
    name: &str,
    flags: u32,
    params: Vec<Parameter>,
    body: Statement,
    synthetic: bool,
) -> MethodNode {
    let mut m = MethodNode::new(none(), name, params, Some(body));
    m.synthetic = synthetic;
    m.late = true;
    m.meta.flags = Some(flags);
    m
}

fn is_anonymous(name: &str) -> bool {
    name.rsplit('$')
        .next()
        .is_some_and(|last| !last.is_empty() && last.chars().all(|c| c.is_ascii_digit()))
        && name.contains('$')
}

fn outer_of(name: &str) -> Option<&str> {
    name.rfind('$').map(|i| &name[..i])
}

fn is_interface(c: &ClassNode) -> bool {
    matches!(
        c.meta.keyword.as_deref(),
        Some("interface") | Some("@interface") | Some("trait")
    )
}

fn is_enum(c: &ClassNode) -> bool {
    c.meta.keyword.as_deref() == Some("enum") || c.kind == ClassKind::EnumConstant
}

/// A variable visible at a point of the outer code, for anonymous classes that capture it.
#[derive(Clone)]
struct Local {
    name: String,
    origin: String,
    dynamic: bool,
    describe: String,
}

/// Runs the generators over every module, in Groovy's phase order.
pub fn run(modules: &mut [&mut Module], unit: &Unit) {
    for (i, m) in modules.iter_mut().enumerate() {
        inner_class_visitor(m, i, unit);
    }
    for (i, m) in modules.iter_mut().enumerate() {
        let names: Vec<String> = m.classes.iter().map(|c| c.name.clone()).collect();
        for name in names {
            inner_class_completion(m, &name, i, unit);
        }
        let names: Vec<String> = m.classes.iter().map(|c| c.name.clone()).collect();
        for name in names {
            enum_completion(m, &name, i, unit);
        }
    }
}

// ---- InnerClassVisitor (SEMANTIC_ANALYSIS) ----------------------------------------------------

struct AnonRequest {
    anon: String,
    is_static: bool,
    in_closure: bool,
    outer: String,
    arg_count: usize,
    captured: Vec<Local>,
}

fn inner_class_visitor(m: &mut Module, module: usize, unit: &Unit) {
    let classes: Vec<(String, ClassKind, bool, bool, bool)> = m
        .classes
        .iter()
        .map(|c| {
            (
                c.name.clone(),
                c.kind,
                is_enum(c),
                is_interface(c),
                c.meta.has("static"),
            )
        })
        .collect();
    let anon_names: Vec<String> = classes
        .iter()
        .filter(|c| c.1 == ClassKind::Inner && is_anonymous(&c.0))
        .map(|c| c.0.clone())
        .collect();
    let free: Vec<(String, Vec<String>)> = m
        .classes
        .iter()
        .filter(|c| anon_names.contains(&c.name))
        .map(|c| (c.name.clone(), free_variables(c)))
        .collect();
    for (name, kind, enumish, interface, is_static) in &classes {
        // `this$0` for a non-static named inner class.
        if !enumish && !interface && *kind == ClassKind::Inner && !is_anonymous(name) && !is_static
        {
            let outer = outer_of(name).unwrap_or_default().to_owned();
            if let Some(c) = m.classes.iter_mut().find(|c| &c.name == name) {
                c.fields.push(generated_field(
                    "this$0",
                    &outer,
                    &outer,
                    ACC_FINAL | ACC_SYNTHETIC,
                ));
            }
        }
        // Constructor calls in the class's code: anonymous classes get their constructor, inner
        // classes get `this` passed.
        let mut requests = Vec::new();
        if let Some(c) = m.classes.iter_mut().find(|c| &c.name == name) {
            let mut w = CallWalker {
                unit,
                module,
                class: name.clone(),
                anon_names: &anon_names,
                requests: &mut requests,
                scopes: vec![],
                in_closure: false,
                is_static: false,
                classes: &classes,
                free: &free,
            };
            w.class(c);
        }
        for r in requests {
            anonymous_constructor(m, &r);
        }
        // An anonymous class of an interface implements it and extends Object.
        if *kind == ClassKind::Inner
            && is_anonymous(name)
            && let Some(c) = m.classes.iter_mut().find(|c| &c.name == name)
            && let Some(sup) = c.super_class.clone()
        {
            let t = unit.resolve(&sup.name, module, Some(name));
            let iface = unit.external(&t.name).is_some_and(|f| f.is_interface())
                || unit.classes.get(&t.name).is_some_and(|s| {
                    matches!(s.meta.keyword.as_deref(), Some("interface") | Some("trait"))
                });
            if iface {
                c.interfaces.push(sup);
                c.super_class = None;
            }
        }
    }
}

fn generated_field(name: &str, ty: &str, origin: &str, flags: u32) -> FieldNode {
    FieldNode {
        meta: Meta {
            type_name: Some(origin.into()),
            flags: Some(flags),
            ..Meta::default()
        },
        span: none(),
        name: name.into(),
        type_name: ty.into(),
        initial: None,
        synthetic: false,
    }
}

struct CallWalker<'a, 'u, 'c> {
    unit: &'u Unit<'c>,
    module: usize,
    class: String,
    anon_names: &'a [String],
    requests: &'a mut Vec<AnonRequest>,
    scopes: Vec<Vec<Local>>,
    in_closure: bool,
    is_static: bool,
    classes: &'a [(String, ClassKind, bool, bool, bool)],
    /// Free variable names of each anonymous class.
    free: &'a [(String, Vec<String>)],
}

impl CallWalker<'_, '_, '_> {
    fn class(&mut self, c: &mut ClassNode) {
        for f in c.fields.iter_mut() {
            self.is_static = f.meta.has("static");
            if let Some(e) = f.initial.as_mut() {
                self.expr(e);
            }
        }
        for p in c.properties.iter_mut() {
            self.is_static = p.meta.has("static");
            if let Some(e) = p.initial.as_mut() {
                self.expr(e);
            }
        }
        for m in c.constructors.iter_mut().chain(c.methods.iter_mut()) {
            if m.late {
                continue;
            }
            self.is_static = m.meta.has("static") || (m.name == "main" && m.span.line == -1);
            self.scopes = vec![m.params.iter().map(|p| self.local_param(p)).collect()];
            if let Some(b) = m.body.as_mut() {
                self.statement(b);
            }
        }
        self.is_static = false;
        self.scopes.clear();
        for s in c.object_initializers.iter_mut() {
            self.statement(s);
        }
    }

    fn local_param(&self, p: &Parameter) -> Local {
        let origin = p.meta.type_name.as_deref().map_or_else(
            || OBJECT.to_owned(),
            |t| self.unit.resolve(t, self.module, Some(&self.class)).name,
        );
        Local {
            name: p.name.clone(),
            dynamic: p.meta.type_name.is_none(),
            describe: format!("Parameter {}{}", p.name, at(p.span)),
            origin,
        }
    }

    fn statement(&mut self, s: &mut Statement) {
        use StatementKind::*;
        match &mut s.kind {
            Block(list) => {
                self.scopes.push(vec![]);
                for x in list.iter_mut() {
                    self.statement(x);
                }
                self.scopes.pop();
            }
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
                collection,
                body,
                variable,
            } => {
                self.scopes.push(vec![]);
                self.expr(collection);
                if let Some(v) = variable {
                    let l = self.local_param(v);
                    if let Some(s) = self.scopes.last_mut() {
                        s.push(l);
                    }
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
                for c in catches.iter_mut() {
                    self.statement(c);
                }
                self.statement(finally);
            }
            Catch { body, param } => {
                self.scopes.push(vec![self.local_param(param)]);
                self.statement(body);
                self.scopes.pop();
            }
            Switch {
                expr,
                cases,
                default,
            } => {
                self.expr(expr);
                for c in cases.iter_mut() {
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

    fn lookup(&self, name: &str) -> Option<Local> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.iter().rev().find(|l| l.name == name).cloned())
    }

    fn expr(&mut self, e: &mut Expr) {
        use ExprKind::*;
        match &mut e.kind {
            Declaration {
                left, right, meta, ..
            } => {
                self.expr(right);
                let vars: Vec<&Expr> = match &left.kind {
                    ArgumentList(l) | Tuple(l) => l.iter().collect(),
                    _ => vec![&**left],
                };
                for (i, v) in vars.into_iter().enumerate() {
                    if let Variable { name } = &v.kind {
                        let written = meta
                            .types
                            .get(i)
                            .cloned()
                            .flatten()
                            .or_else(|| meta.type_name.clone());
                        let origin = written.as_deref().map_or_else(
                            || OBJECT.to_owned(),
                            |t| self.unit.resolve(t, self.module, Some(&self.class)).name,
                        );
                        let l = Local {
                            name: name.clone(),
                            origin,
                            dynamic: written.is_none(),
                            describe: format!("VariableExpression {name}{}", at(v.span)),
                        };
                        if let Some(s) = self.scopes.last_mut() {
                            s.push(l);
                        }
                    }
                }
            }
            ConstructorCall {
                type_name,
                arguments,
                ..
            } => {
                self.expr(arguments);
                if self.anon_names.contains(type_name) {
                    let arg_count = match &arguments.kind {
                        ArgumentList(l) | Tuple(l) => l.len(),
                        _ => 0,
                    };
                    let captured = self.captured_by(type_name);
                    let req = AnonRequest {
                        anon: type_name.clone(),
                        is_static: !self.in_closure && self.is_static,
                        in_closure: self.in_closure,
                        outer: self.class.clone(),
                        arg_count,
                        captured: captured.clone(),
                    };
                    // The call passes `this` (unless static) and the captured variables first.
                    if let ArgumentList(list) | Tuple(list) = &mut arguments.kind {
                        let mut front = Vec::new();
                        if !req.is_static {
                            let ty = if req.in_closure {
                                "groovy.lang.Closure".to_owned()
                            } else {
                                self.class.clone()
                            };
                            front.push(ex(GeneratedVariable {
                                name: "this".into(),
                                ty: ty.clone(),
                                origin: ty,
                                dynamic: false,
                                accessed: None,
                            }));
                        }
                        for l in &captured {
                            front.push(ex(GeneratedVariable {
                                name: l.name.clone(),
                                ty: l.origin.clone(),
                                origin: l.origin.clone(),
                                dynamic: l.dynamic,
                                accessed: Some(l.describe.clone()),
                            }));
                        }
                        list.splice(0..0, front);
                    }
                    self.requests.push(req);
                } else {
                    self.pass_this(type_name, arguments);
                }
            }
            Closure { params, body } | Lambda { params, body } => {
                let saved = self.in_closure;
                self.in_closure = true;
                let mut scope: Vec<Local> = params.iter().map(|p| self.local_param(p)).collect();
                if params.is_empty() {
                    scope.push(Local {
                        name: "it".into(),
                        origin: OBJECT.into(),
                        dynamic: true,
                        describe: "Parameter it".into(),
                    });
                }
                self.scopes.push(scope);
                self.statement(body);
                self.scopes.pop();
                self.in_closure = saved;
            }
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
            StaticMethodCall { arguments, .. } => self.expr(arguments),
            Binary { left, right, .. } => {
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
                self.expr(value);
                self.expr(otherwise);
            }
            Boolean(x) | Not(x) | Postfix(x) | Prefix(x) | UnaryMinus(x) | UnaryPlus(x)
            | BitwiseNegation(x) | Spread(x) | SpreadMap(x) => self.expr(x),
            Cast { expr, .. } => self.expr(expr),
            ArgumentList(l) | Tuple(l) | NamedArgumentList(l) | List(l) | Map(l)
            | ClosureList(l) => {
                for x in l.iter_mut() {
                    self.expr(x);
                }
            }
            Array { values, sizes, .. } => {
                for x in values.iter_mut().chain(sizes.iter_mut()) {
                    self.expr(x);
                }
            }
            MapEntry { key, value } => {
                self.expr(key);
                self.expr(value);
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
                for x in strings.iter_mut().chain(values.iter_mut()) {
                    self.expr(x);
                }
            }
            _ => {}
        }
    }

    /// `passThisReference`: `new Inner(...)` of a non-static named inner class, from code that
    /// is not static, gets `this` as first argument.
    fn pass_this(&mut self, type_name: &str, arguments: &mut Expr) {
        let t = self.unit.resolve(type_name, self.module, Some(&self.class));
        let Some((name, kind, enumish, interface, is_static)) =
            self.classes.iter().find(|c| c.0 == t.name)
        else {
            return;
        };
        if *kind != ClassKind::Inner || *enumish || *interface || *is_static || is_anonymous(name) {
            return;
        }
        if self.is_static || outer_of(name) != Some(self.class.as_str()) {
            return;
        }
        if let ExprKind::ArgumentList(list) | ExprKind::Tuple(list) = &mut arguments.kind {
            list.insert(0, this_var());
        }
    }

    /// The outer variables an anonymous class's code uses, in order of first use: its free
    /// names that are locals or parameters here.
    fn captured_by(&self, anon: &str) -> Vec<Local> {
        let free = self
            .free
            .iter()
            .find(|(n, _)| n == anon)
            .map(|(_, f)| f.clone())
            .unwrap_or_default();
        free.iter().filter_map(|name| self.lookup(name)).collect()
    }
}

fn at(span: Span) -> String {
    if span.line == -1 {
        String::new()
    } else {
        format!("@{}:{}", span.line, span.column)
    }
}

/// `InnerClassVisitor.visitConstructorCallExpression` for an anonymous class: its constructor,
/// `this$0` and the holders of captured variables.
fn anonymous_constructor(m: &mut Module, r: &AnonRequest) {
    let Some(c) = m.classes.iter_mut().find(|c| c.name == r.anon) else {
        return;
    };
    if !c.constructors.is_empty() {
        return;
    }
    let additional = usize::from(!r.is_static) + r.captured.len();
    let super_params: Vec<Parameter> = (0..r.arg_count)
        .map(|i| param(&format!("p{additional}{i}"), OBJECT))
        .collect();
    let mut body = vec![stmt(ctor_call(
        OBJECT,
        tuple(super_params.iter().map(var_of).collect()),
    ))];
    let mut params = Vec::new();
    if !r.is_static {
        let enclosing = if r.in_closure {
            "groovy.lang.Closure".to_owned()
        } else {
            r.outer.clone()
        };
        let this_param = param("p0", &enclosing);
        c.fields.push(generated_field(
            "this$0",
            &enclosing,
            &enclosing,
            ACC_FINAL | ACC_SYNTHETIC,
        ));
        body.push(stmt(binary(
            "=",
            field_x("this$0", &enclosing),
            var_of(&this_param),
        )));
        params.push(this_param);
    }
    for l in &r.captured {
        let i = params.len();
        params.push(param_with_origin(
            &format!("p{i}"),
            "groovy.lang.Reference",
            &l.origin,
        ));
        c.fields.insert(
            0,
            generated_field(
                &l.name,
                "groovy.lang.Reference",
                wrapper(&l.origin),
                ACC_PUBLIC | ACC_SYNTHETIC,
            ),
        );
    }
    params.extend(super_params);
    let mut ctor = method("<init>", ACC_SYNTHETIC, params, block(body), false);
    ctor.is_constructor = true;
    c.constructors.push(ctor);
}

// ---- InnerClassCompletionVisitor (CANONICALIZATION) -------------------------------------------

/// `getObjectDistance`: how many superclasses up to `Object`.
fn object_distance(unit: &Unit, name: &str) -> usize {
    let mut count = 0;
    let mut current = Some(name.to_owned());
    while let Some(n) = current {
        if n == OBJECT {
            break;
        }
        count += 1;
        current = if let Some(src) = unit.classes.get(&n) {
            Some(unit.super_of(src).name)
        } else {
            unit.external(&n)
                .and_then(|f| f.super_class.as_ref().map(|s| s.name.clone()))
        };
    }
    count
}

fn inner_class_completion(m: &mut Module, name: &str, _module: usize, unit: &Unit) {
    let has_inner = m
        .classes
        .iter()
        .any(|c| outer_of(&c.name) == Some(name) && c.kind != ClassKind::EnumConstant);
    let Some(c) = m.classes.iter_mut().find(|c| c.name == name) else {
        return;
    };
    let inner = c.kind == ClassKind::Inner && !is_enum(c) && !is_interface(c);
    let anonymous = inner && is_anonymous(name);
    if inner && !anonymous && c.constructors.is_empty() {
        let mut ctor = method("<init>", ACC_PUBLIC, vec![], block(vec![]), false);
        ctor.is_constructor = true;
        ctor.body = None;
        c.constructors.push(ctor);
    }
    if is_enum(c) || is_interface(c) {
        return;
    }
    if has_inner {
        let d = object_distance(unit, name);
        let this = || ex(ExprKind::This);
        let (n, a) = (param("name", STRING), param("args", OBJECT));
        let code = method_dispatcher(&this, &n, &a);
        c.methods.push(method(
            &format!("this$dist$invoke${d}"),
            ACC_PUBLIC,
            vec![n, a],
            block(code),
            true,
        ));
        let (n, v) = (param("name", STRING), param("value", OBJECT));
        let code = property_setter(&this, &n, &v);
        c.methods.push(method(
            &format!("this$dist$set${d}"),
            ACC_PUBLIC,
            vec![n, v],
            block(code),
            true,
        ));
        let n = param("name", STRING);
        let code = property_getter(&this, &n);
        c.methods.push(method(
            &format!("this$dist$get${d}"),
            ACC_PUBLIC,
            vec![n],
            block(code),
            true,
        ));
    }
    if !inner {
        return;
    }
    let outer = outer_of(name).unwrap_or_default().to_owned();
    let has_this0 = c.fields.iter().any(|f| f.name == "this$0");
    let is_static = !has_this0;
    // addThisReference on every constructor of a non-static named inner class.
    if !anonymous && !c.meta.has("static") {
        for ctor in c.constructors.iter_mut() {
            add_this_reference(ctor, &outer);
        }
    }
    add_mop_methods(c, &outer, is_static);
}

fn add_this_reference(ctor: &mut MethodNode, outer: &str) {
    let mut unique = "$p".to_owned();
    loop {
        unique.push('$');
        if !ctor.params.iter().any(|p| p.name == unique) {
            break;
        }
    }
    let this_param = param(&unique, outer);
    let assign = block(vec![stmt(binary(
        "=",
        field_x("this$0", outer),
        var_of(&this_param),
    ))]);
    let mut list = match ctor.body.take() {
        Some(Statement {
            kind: StatementKind::Block(list),
            span,
        }) => (list, span),
        Some(other) => (vec![other], Span::NONE),
        None => (vec![], Span::NONE),
    };
    let first_special = list.0.first().and_then(|s| match &s.kind {
        StatementKind::Expression(Expr {
            kind: ExprKind::ConstructorCall { type_name, .. },
            ..
        }) if type_name == OBJECT => Some(()),
        _ => None,
    });
    if first_special.is_none() {
        list.0.insert(0, stmt(ctor_call(OBJECT, tuple(vec![]))));
    }
    list.0.insert(1, assign);
    ctor.body = Some(Statement::new(list.1, StatementKind::Block(list.0)));
    ctor.params.insert(0, this_param);
}

/// A missing-member handler: name, whether it is the static variant, parameters.
type Handler<'a> = (&'a str, bool, &'a [(&'a str, &'a str)]);

fn add_mop_methods(c: &mut ClassNode, outer: &str, is_static: bool) {
    let handlers: [Handler; 6] = [
        (
            "methodMissing",
            false,
            &[("name", STRING), ("args", OBJECT)],
        ),
        (
            "$static_methodMissing",
            true,
            &[("name", STRING), ("args", OBJECT)],
        ),
        (
            "propertyMissing",
            false,
            &[("name", STRING), ("value", OBJECT)],
        ),
        (
            "$static_propertyMissing",
            true,
            &[("name", STRING), ("value", OBJECT)],
        ),
        ("propertyMissing", false, &[("name", STRING)]),
        ("$static_propertyMissing", true, &[("name", STRING)]),
    ];
    for (name, static_handler, ps) in handlers {
        if c.methods
            .iter()
            .any(|m| m.name == name && m.params.len() == ps.len() && !m.synthetic)
        {
            continue;
        }
        let params: Vec<Parameter> = ps.iter().map(|(n, t)| param(n, t)).collect();
        let dispatch_to_class = static_handler || is_static;
        let mut handle = Vec::new();
        if dispatch_to_class {
            let target = shared(class_x(outer));
            handle = match (name.ends_with("methodMissing"), params.len()) {
                (true, _) => method_dispatcher(&target, &params[0], &params[1]),
                (false, 2) => property_setter(&target, &params[0], &params[1]),
                _ => property_getter(&target, &params[0]),
            };
        }
        let method_missing = name.ends_with("methodMissing");
        let exception = if method_missing {
            "groovy.lang.MissingMethodException"
        } else {
            "groovy.lang.MissingPropertyException"
        };
        let not_found = param("notFound", exception);
        let self_type = if static_handler {
            this_var()
        } else {
            call(
                this_var(),
                konst("String:getClass"),
                ex(ExprKind::NoArguments),
                "getClass",
            )
        };
        let (first, last) = if method_missing {
            ("method", "arguments")
        } else {
            ("property", "cause")
        };
        let thrown = ctor_call(
            exception,
            args(vec![
                property(var_of(&not_found), konst(&format!("String:{first}")), first),
                self_type,
                property(var_of(&not_found), konst(&format!("String:{last}")), last),
            ]),
        );
        let body = st(StatementKind::TryCatch {
            body: Box::new(block(handle)),
            catches: vec![st(StatementKind::Catch {
                body: Box::new(st(StatementKind::Throw(thrown))),
                param: Box::new(not_found),
            })],
            finally: Box::new(Statement::empty()),
        });
        let flags = ACC_PUBLIC | if static_handler { ACC_STATIC } else { 0 };
        c.methods.push(method(name, flags, params, body, true));
    }
}

// ---- EnumCompletionVisitor (CANONICALIZATION) -------------------------------------------------

fn enum_completion(m: &mut Module, name: &str, module: usize, unit: &Unit) {
    let Some(idx) = m.classes.iter().position(|c| c.name == name) else {
        return;
    };
    if !is_enum(&m.classes[idx]) {
        return;
    }
    let aic = m.classes[idx].kind == ClassKind::EnumConstant;
    let enum_name = if aic {
        outer_of(name).unwrap_or_default().to_owned()
    } else {
        name.to_owned()
    };
    let non_synthetic = |c: &ClassNode| c.constructors.iter().filter(|k| !k.synthetic).count();
    if non_synthetic(&m.classes[idx]) == 0 {
        // A constant class reuses the enum's own constructors' parameters (the same nodes).
        let super_ctors: Vec<Vec<Parameter>> = if aic {
            m.classes
                .iter_mut()
                .find(|c| c.name == enum_name)
                .map(|e| {
                    e.constructors
                        .iter_mut()
                        .filter(|k| !k.synthetic)
                        .map(|k| {
                            for p in k.params.iter_mut() {
                                p.alias.get_or_insert_with(|| Rc::new(()));
                            }
                            k.params.clone()
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            vec![]
        };
        let c = &mut m.classes[idx];
        if !super_ctors.is_empty() {
            for ps in super_ctors {
                let mut k = method("<init>", ACC_PRIVATE, ps, block(vec![]), false);
                k.is_constructor = true;
                c.constructors.push(k);
            }
        } else {
            add_special_map_constructors(c, name);
        }
    }
    let mut bridges = Vec::new();
    let c = &mut m.classes[idx];
    let class_name = c.name.clone();
    let resolve = |p: &Parameter| {
        p.meta.type_name.as_deref().map_or_else(
            || OBJECT.to_owned(),
            |t| unit.resolve(t, module, Some(&class_name)).name,
        )
    };
    for ctor in c.constructors.iter_mut().filter(|k| !k.synthetic) {
        if let Some(newp) = transform_enum_constructor(ctor, aic, &enum_name, &resolve) {
            bridges.push(newp);
        }
    }
    if let Some(e) = m.classes.iter_mut().find(|c| c.name == enum_name) {
        for newp in bridges {
            bridge_constructor(e, &newp, &enum_name);
        }
    }
}

fn add_special_map_constructors(c: &mut ClassNode, class_name: &str) {
    let enum_name = class_name;
    let message = format!(
        "One of the enum constants for enum {enum_name} was initialized with null. Please use a non-null value or define your own constructor."
    );
    let named = param("__namedArgs", "java.util.LinkedHashMap");
    let nv = shared(var_of(&named));
    let mut process = Vec::new();
    for p in c.properties.iter().filter(|p| !p.meta.has("static")) {
        let contains = call(
            nv(),
            konst("String:containsKey"),
            tuple(vec![konst(&format!("String:{}", p.name))]),
            "containsKey",
        );
        let ty = p.meta.type_name.clone().unwrap_or_else(|| OBJECT.into());
        let target = ex(ExprKind::GeneratedVariable {
            name: p.name.clone(),
            ty: ty.clone(),
            origin: ty,
            dynamic: false,
            accessed: Some(format!("PropertyNode {}{}", p.name, at(p.span))),
        });
        process.push(if_s(
            boolean(contains),
            stmt(binary(
                "=",
                target,
                property(nv(), konst(&format!("String:{}", p.name)), &p.name),
            )),
        ));
    }
    process.push(stmt(ex(ExprKind::StaticMethodCall {
        method: "checkPropNames".into(),
        arguments: bx(args(vec![this_var(), nv()])),
    })));
    let check = st(StatementKind::If {
        boolean: boolean(binary("==", konst("null"), nv())),
        then: Box::new(st(StatementKind::Throw(ctor_call(
            "java.lang.IllegalArgumentException",
            args(vec![konst(&format!("String:{message}"))]),
        )))),
        otherwise: Box::new(block(process)),
    });
    let mut k = method(
        "<init>",
        ACC_PRIVATE,
        vec![named],
        block(vec![check]),
        false,
    );
    k.is_constructor = true;
    c.constructors.push(k);
    let no_arg = stmt(ctor_call(
        OBJECT,
        tuple(vec![ctor_call(
            "java.util.LinkedHashMap",
            ex(ExprKind::EmptyArguments),
        )]),
    ));
    let mut k = method("<init>", ACC_PRIVATE, vec![], block(vec![no_arg]), false);
    k.is_constructor = true;
    c.constructors.push(k);
}

/// `transformConstructor`: prepends `__str` and `__int` and passes them on. Returns the new
/// parameters when an enum constant class needs a bridge constructor in the enum.
fn transform_enum_constructor(
    ctor: &mut MethodNode,
    aic: bool,
    enum_name: &str,
    resolve: &dyn Fn(&Parameter) -> String,
) -> Option<Vec<Parameter>> {
    let first_call = ctor.body.as_mut().and_then(|b| match &mut b.kind {
        StatementKind::Block(list) => list.first_mut(),
        _ => None,
    });
    let mut chained = false;
    if let Some(Statement {
        kind:
            StatementKind::Expression(Expr {
                kind: ExprKind::ConstructorCall { type_name, .. },
                ..
            }),
        ..
    }) = &first_call
        && type_name == OBJECT
    {
        chained = true;
    }
    let s = param("__str", STRING);
    let i = param("__int", "int");
    let (sv, iv) = (var_of(&s), var_of(&i));
    let old = std::mem::take(&mut ctor.params);
    ctor.params = vec![s, i];
    ctor.params.extend(old.iter().cloned());
    if chained {
        if let Some(Statement {
            kind:
                StatementKind::Expression(Expr {
                    kind: ExprKind::ConstructorCall { arguments, .. },
                    ..
                }),
            ..
        }) = ctor.body.as_mut().and_then(|b| match &mut b.kind {
            StatementKind::Block(list) => list.first_mut(),
            _ => None,
        }) && let ExprKind::ArgumentList(list) | ExprKind::Tuple(list) = &mut arguments.kind
        {
            list.splice(0..0, [sv, iv]);
        }
        return None;
    }
    let mut a = vec![sv, iv];
    let mut bridge = None;
    if aic {
        a.extend(old.iter().map(|p| var_of_written(p, &resolve(p))));
        a.push(cast(enum_name, ex(ExprKind::NullConstant)));
        // The bridge constructor's parameters take the resolved types.
        bridge = Some(
            ctor.params
                .iter()
                .map(|p| {
                    if p.meta.flags.is_some() {
                        p.clone()
                    } else {
                        param(&p.name, &resolve(p))
                    }
                })
                .collect(),
        );
    }
    let mut code = vec![stmt(ctor_call(OBJECT, args(a)))];
    if let Some(b) = ctor.body.take() {
        code.push(b);
    }
    ctor.body = Some(block(code));
    bridge
}

fn bridge_constructor(e: &mut ClassNode, p: &[Parameter], enum_name: &str) {
    let mut params: Vec<Parameter> = p
        .iter()
        .enumerate()
        .map(|(i, x)| param(&format!("p{i}"), &x.type_name))
        .collect();
    params.push(param("$anonymous", enum_name));
    let call = stmt(ctor_call(
        OBJECT,
        args(params[..p.len()].iter().map(var_of).collect()),
    ));
    let mut k = method("<init>", ACC_SYNTHETIC, params, call, true);
    k.is_constructor = true;
    e.constructors.push(k);
}

/// The variable names a class's code uses without declaring them (as locals, parameters or
/// fields of the class), in order of first use.
fn free_variables(c: &ClassNode) -> Vec<String> {
    struct Free {
        scopes: Vec<Vec<String>>,
        fields: Vec<String>,
        out: Vec<String>,
    }
    impl Free {
        fn declared(&self, n: &str) -> bool {
            self.fields.iter().any(|f| f == n)
                || self.scopes.iter().any(|s| s.iter().any(|x| x == n))
        }
        fn declare(&mut self, n: &str) {
            if let Some(s) = self.scopes.last_mut() {
                s.push(n.to_owned());
            }
        }
        fn statement(&mut self, s: &Statement) {
            use StatementKind::*;
            match &s.kind {
                Block(list) => {
                    self.scopes.push(vec![]);
                    list.iter().for_each(|x| self.statement(x));
                    self.scopes.pop();
                }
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
                    collection,
                    body,
                    variable,
                } => {
                    self.scopes.push(vec![]);
                    self.expr(collection);
                    if let Some(v) = variable {
                        self.declare(&v.name);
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
                    catches.iter().for_each(|x| self.statement(x));
                    self.statement(finally);
                }
                Catch { body, param } => {
                    self.scopes.push(vec![param.name.clone()]);
                    self.statement(body);
                    self.scopes.pop();
                }
                Switch {
                    expr,
                    cases,
                    default,
                } => {
                    self.expr(expr);
                    cases.iter().for_each(|x| self.statement(x));
                    self.statement(default);
                }
                Case { expr, body } => {
                    self.expr(expr);
                    self.statement(body);
                }
                Break | Continue | Empty => {}
            }
        }
        fn expr(&mut self, e: &Expr) {
            use ExprKind::*;
            match &e.kind {
                Variable { name } => {
                    if name != "this"
                        && name != "super"
                        && !self.declared(name)
                        && !self.out.contains(name)
                    {
                        self.out.push(name.clone());
                    }
                }
                Declaration { left, right, .. } => {
                    self.expr(right);
                    let vars: Vec<&Expr> = match &left.kind {
                        ArgumentList(l) | Tuple(l) => l.iter().collect(),
                        _ => vec![&**left],
                    };
                    for v in vars {
                        if let Variable { name } = &v.kind {
                            self.declare(name);
                        }
                    }
                }
                Closure { params, body } | Lambda { params, body } => {
                    let mut scope: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                    if params.is_empty() {
                        scope.push("it".into());
                    }
                    self.scopes.push(scope);
                    self.statement(body);
                    self.scopes.pop();
                }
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
                Binary { left, right, .. } => {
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
                    self.expr(value);
                    self.expr(otherwise);
                }
                Boolean(x) | Not(x) | Postfix(x) | Prefix(x) | UnaryMinus(x) | UnaryPlus(x)
                | BitwiseNegation(x) | Spread(x) | SpreadMap(x) => self.expr(x),
                Cast { expr, .. } => self.expr(expr),
                ArgumentList(l) | Tuple(l) | NamedArgumentList(l) | List(l) | Map(l)
                | ClosureList(l) => {
                    l.iter().for_each(|x| self.expr(x));
                }
                Array { values, sizes, .. } => {
                    values.iter().chain(sizes).for_each(|x| self.expr(x))
                }
                MapEntry { key, value } => {
                    self.expr(key);
                    self.expr(value);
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
                    strings.iter().chain(values).for_each(|x| self.expr(x))
                }
                _ => {}
            }
        }
    }
    let fields = c
        .fields
        .iter()
        .map(|f| f.name.clone())
        .chain(c.properties.iter().map(|p| p.name.clone()))
        .collect();
    let mut f = Free {
        scopes: vec![],
        fields,
        out: vec![],
    };
    for x in &c.fields {
        if let Some(e) = &x.initial {
            f.expr(e);
        }
    }
    for m in c.constructors.iter().chain(&c.methods) {
        f.scopes = vec![m.params.iter().map(|p| p.name.clone()).collect()];
        if let Some(b) = &m.body {
            f.statement(b);
        }
    }
    f.out
}
