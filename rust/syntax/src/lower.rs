//! Lowers tree-sitter's concrete syntax tree to the Groovy AST of [`crate::ast`], with the node
//! kinds and positions Groovy 4.0.26's `AstBuilder` gives at the end of CONVERSION.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use tree_sitter::Node;

use crate::ast::*;
use crate::pos::Positions;

pub struct Lowerer<'a> {
    pos: Positions<'a>,
    package: String,
    script_name: String,
    /// Numbers of the variables Groovy generates: `__$$sev<n>` for switch expressions,
    /// `__$$primaryExc<n>` and friends for try-with-resources.
    switch_seq: Cell<u32>,
    resource_seq: Cell<u32>,
    /// Classes in the order Groovy adds them to the module: a slot is reserved when a class
    /// starts, so inner and anonymous classes found inside it come after it.
    classes: RefCell<Vec<Option<ClassNode>>>,
    /// Names of the classes being lowered, innermost last (anonymous classes are named after it).
    enclosing: RefCell<Vec<String>>,
    /// Next number for `Outer$N` anonymous class names, per enclosing class.
    anonymous: RefCell<HashMap<String, u32>>,
    /// Enum constant bodies tree-sitter cannot parse in place (see `lib.rs`), lowered on their
    /// own, by the byte where the body starts.
    enum_bodies: RefCell<HashMap<usize, ClassNode>>,
}

/// An enum constant, for the code Groovy's `EnumVisitor` generates.
struct EnumConstant {
    name: String,
    args: Vec<Expr>,
}

const CLASS_KINDS: &[&str] = &[
    "class_declaration",
    "interface_declaration",
    "enum_declaration",
    "trait_declaration",
    "record_declaration",
    "annotation_type_declaration",
];

fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|c| !is_comment(*c))
        .collect()
}

fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

fn is_comment(node: Node) -> bool {
    matches!(
        node.kind(),
        "line_comment" | "block_comment" | "groovydoc_comment" | "shebang"
    )
}

fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_by_field_name(name)
}

fn bx(e: Expr) -> Box<Expr> {
    Box::new(e)
}

impl<'a> Lowerer<'a> {
    pub fn new(text: &'a str, script_name: &str) -> Self {
        // Groovy names the script class after the file, with characters that cannot appear in a
        // Java identifier replaced by `_`.
        let script_name = script_name
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if c == '_' || c == '$' || c.is_alphabetic() || (i > 0 && c.is_numeric()) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Lowerer {
            pos: Positions::new(text),
            package: String::new(),
            script_name,
            switch_seq: Cell::new(0),
            resource_seq: Cell::new(0),
            classes: RefCell::new(Vec::new()),
            enclosing: RefCell::new(Vec::new()),
            anonymous: RefCell::new(HashMap::new()),
            enum_bodies: RefCell::new(HashMap::new()),
        }
    }

    /// Registers the separately lowered body of an enum constant starting at `start`.
    pub fn add_enum_body(&self, start: usize, class: ClassNode) {
        self.enum_bodies.borrow_mut().insert(start, class);
    }

    /// Lowers the members of a class body into a fresh class node (for enum constant bodies
    /// lowered on their own).
    pub fn body_class(&self, root: Node) -> Option<ClassNode> {
        let decl = named_children(root)
            .into_iter()
            .find(|n| n.kind() == "class_declaration")?;
        let body = field(decl, "body")?;
        let mut c = ClassNode::new(self.span(body), ClassKind::EnumConstant, String::new());
        self.enclosing.borrow_mut().push(String::new());
        self.members(body, &mut c, "", false);
        self.enclosing.borrow_mut().pop();
        Some(c)
    }

    fn reserve(&self) -> usize {
        let mut classes = self.classes.borrow_mut();
        classes.push(None);
        classes.len() - 1
    }

    fn fill(&self, slot: usize, c: ClassNode) {
        if let Some(s) = self.classes.borrow_mut().get_mut(slot) {
            *s = Some(c);
        }
    }

    /// `Outer$N` for the next anonymous class inside the innermost enclosing class.
    fn anonymous_name(&self) -> String {
        let outer = self.enclosing.borrow().last().cloned().unwrap_or_default();
        let mut counters = self.anonymous.borrow_mut();
        let n = counters.entry(outer.clone()).or_insert(0);
        *n += 1;
        format!("{outer}${n}")
    }

    fn span(&self, n: Node) -> Span {
        self.pos.span(n)
    }

    fn text(&self, n: Node) -> &'a str {
        self.pos.text(n)
    }

    // ---- module ------------------------------------------------------------------------------

    pub fn module(&mut self, root: Node) -> Module {
        let mut m = Module::default();
        let mut script_statements = Vec::new();
        let mut script_methods = Vec::new();
        let mut prev: Option<Node> = None;
        for item in named_children(root) {
            match item.kind() {
                "package_declaration" => {
                    m.package_span = self.span(item);
                    if let Some(n) = named_children(item)
                        .into_iter()
                        .find(|c| c.kind() != "annotation")
                    {
                        self.package = format!("{}.", self.text(n));
                    }
                }
                "import_declaration" => self.import(item, &mut m),
                k if CLASS_KINDS.contains(&k) => self.class(item, None),
                "method_declaration" => script_methods.push(self.method(item, false)),
                _ => {
                    if !self.merge_command(prev, item, &mut script_statements)
                        && let Some(s) = self.statement(item)
                    {
                        script_statements.push(s);
                    }
                }
            }
            prev = Some(item);
        }
        let classes: Vec<ClassNode> = self.classes.take().into_iter().flatten().collect();
        // ModuleNode makes a script class when there are statements or script methods, or when
        // the file declares no class at all.
        if !script_statements.is_empty() || !script_methods.is_empty() || classes.is_empty() {
            m.classes
                .push(self.script_class(script_statements, script_methods));
        }
        m.classes.extend(classes);
        m.package = self.package.clone();
        m
    }

    fn import(&self, item: Node, m: &mut Module) {
        let span = self.span(item);
        let toks = children(item);
        let is_static = toks.iter().any(|t| t.kind() == "static");
        let is_star = toks
            .iter()
            .any(|t| t.kind() == "*" || t.kind() == "asterisk")
            || self
                .text(item)
                .trim_end_matches(';')
                .trim_end()
                .ends_with(".*");
        let name = field(item, "name")
            .map(|n| self.text(n).to_owned())
            .unwrap_or_default();
        let alias = field(item, "alias").map(|n| self.text(n).to_owned());
        let text = if is_star && !is_static {
            format!("import {name}.*")
        } else if is_star {
            format!("import static {name}.*")
        } else if is_static {
            let (class, member) = name.rsplit_once('.').unwrap_or(("", name.as_str()));
            match alias {
                Some(a) if a != member => format!("import static {class}.{member} as {a}"),
                _ => format!("import static {class}.{member}"),
            }
        } else {
            let simple = name.rsplit('.').next().unwrap_or_default().to_owned();
            format!("import {name} as {}", alias.unwrap_or(simple))
        };
        let import = Import { span, text };
        match (is_static, is_star) {
            (false, false) => m.imports.push(import),
            (false, true) => m.star_imports.push(import),
            (true, false) => m.static_imports.push(import),
            (true, true) => m.static_star_imports.push(import),
        }
    }

    fn script_class(&self, statements: Vec<Statement>, methods: Vec<MethodNode>) -> ClassNode {
        let span = match (statements.first(), statements.last()) {
            (Some(a), Some(b)) => a.span.to(b.span),
            _ => Span::NONE,
        };
        let name = format!("{}{}", self.package, self.script_name);
        let none = Span::NONE;
        let context = Expr::new(
            none,
            ExprKind::Variable {
                name: "context".into(),
            },
        );
        let super_call = Expr::new(
            none,
            ExprKind::ConstructorCall {
                type_name: "java.lang.Object".into(),
                arguments: bx(Expr::new(none, ExprKind::ArgumentList(vec![context]))),
                special: Some("super"),
                type_span: Span::NONE,
            },
        );
        let constructors = vec![
            MethodNode::new(
                none,
                "<init>",
                vec![],
                Some(Statement::new(none, StatementKind::Block(vec![]))),
            ),
            MethodNode::new(
                none,
                "<init>",
                vec![Parameter {
                    alias: None,
                    meta: Meta::default(),
                    span: none,
                    name: "context".into(),
                    type_name: "groovy.lang.Binding".into(),
                    default: None,
                }],
                Some(Statement::new(none, StatementKind::Expression(super_call))),
            ),
        ];
        let run_script = Expr::new(
            none,
            ExprKind::StaticMethodCall {
                method: "runScript".into(),
                arguments: bx(Expr::new(
                    none,
                    ExprKind::ArgumentList(vec![
                        Expr::new(
                            none,
                            ExprKind::Class {
                                type_name: name.clone(),
                            },
                        ),
                        Expr::new(
                            none,
                            ExprKind::Variable {
                                name: "args".into(),
                            },
                        ),
                    ]),
                )),
            },
        );
        let main = MethodNode::new(
            none,
            "main",
            vec![Parameter {
                alias: None,
                meta: Meta::default(),
                span: none,
                name: "args".into(),
                type_name: "java.lang.String[]".into(),
                default: None,
            }],
            Some(Statement::new(none, StatementKind::Expression(run_script))),
        );
        let run_body = if statements.is_empty() {
            vec![Statement::new(
                none,
                StatementKind::Return(Expr::new(
                    none,
                    ExprKind::Constant {
                        value: "null".into(),
                    },
                )),
            )]
        } else {
            statements
        };
        let run = MethodNode::new(
            none,
            "run",
            vec![],
            Some(Statement::new(none, StatementKind::Block(run_body))),
        );
        let mut all_methods = vec![main, run];
        all_methods.extend(methods);
        let mut c = ClassNode::new(span, ClassKind::Class, name);
        c.is_script = true;
        c.constructors = constructors;
        c.methods = all_methods;
        c
    }

    // ---- classes -----------------------------------------------------------------------------

    fn class(&self, item: Node, outer: Option<&str>) {
        let simple = field(item, "name")
            .map(|n| self.text(n))
            .unwrap_or_default();
        let name = match outer {
            Some(o) => format!("{o}${simple}"),
            None => format!("{}{simple}", self.package),
        };
        // A member class starts at its `class` keyword (its modifiers belong to the member);
        // a top-level class includes its modifiers and annotations.
        let span = match outer {
            Some(_) => children(item)
                .into_iter()
                .find(|c| {
                    matches!(
                        c.kind(),
                        "class" | "interface" | "enum" | "trait" | "record" | "@interface"
                    )
                })
                .map(|k| self.span(k).to(self.span(item)))
                .unwrap_or_else(|| self.span(item)),
            None => self.span(item),
        };
        let kind = if outer.is_some() {
            ClassKind::Inner
        } else {
            ClassKind::Class
        };
        let mut c = ClassNode::new(span, kind, name.clone());
        for part in named_children(item) {
            match part.kind() {
                "superclass" => {
                    if let Some(t) = named_children(part).into_iter().next() {
                        c.super_class = Some(TypeRef {
                            span: self.span(t),
                            name: self.type_name(t),
                        });
                    }
                }
                "super_interfaces" | "extends_interfaces" => {
                    for t in self.type_list(part) {
                        c.interfaces.push(TypeRef {
                            span: self.span(t),
                            name: self.type_name(t),
                        });
                    }
                }
                _ => {}
            }
        }
        c.annotation_values = self.annotation_values(item);
        c.meta = self.meta(item, None);
        if item.kind() == "annotation_type_declaration" {
            c.meta.keyword = Some("@interface".into());
        }
        let is_enum = item.kind() == "enum_declaration";
        // An enum's constant classes are added to the module before the enum itself.
        let slot = if is_enum { None } else { Some(self.reserve()) };
        self.enclosing.borrow_mut().push(name.clone());
        let mut constants = Vec::new();
        let body = field(item, "body");
        if is_enum && let Some(body) = body {
            for member in named_children(body)
                .into_iter()
                .filter(|m| m.kind() == "enum_constant")
            {
                constants.push(self.enum_constant(member, &mut c));
            }
        }
        let slot = slot.unwrap_or_else(|| self.reserve());
        if item.kind() == "record_declaration" {
            self.record_components(item, &mut c);
        }
        if let Some(body) = body {
            self.members(
                body,
                &mut c,
                simple,
                item.kind() == "annotation_type_declaration",
            );
        }
        if is_enum {
            self.complete_enum(&mut c, &constants);
        }
        self.enclosing.borrow_mut().pop();
        self.fill(slot, c);
    }

    /// The members of a class body, in source order.
    fn members(&self, body: Node, c: &mut ClassNode, simple: &str, is_annotation: bool) {
        for member in named_children(body) {
            match member.kind() {
                "field_declaration" => self.field_decl(member, c),
                "method_declaration" => {
                    let mut m = self.method(member, false);
                    if is_annotation && let Some(d) = field(member, "default") {
                        // An annotation member's default value becomes its code.
                        let e = self.expr(d);
                        m.body = Some(Statement::new(e.span, StatementKind::Expression(e)));
                    }
                    c.methods.push(m);
                }
                "constructor_declaration" => {
                    // tree-sitter reads `public abc() {}` as a constructor; Groovy makes it a
                    // method unless the name is the class's.
                    let is_ctor = field(member, "name").is_none_or(|n| self.text(n) == simple);
                    let m = self.method(member, is_ctor);
                    if is_ctor {
                        c.constructors.push(m)
                    } else {
                        c.methods.push(m)
                    }
                }
                "compact_constructor_declaration" => {
                    // A record's compact constructor is kept as a closure in an annotation.
                    let block = field(member, "body")
                        .map(|b| self.block(b))
                        .unwrap_or_else(Statement::empty);
                    c.annotation_values.push(Expr::new(
                        Span::NONE,
                        ExprKind::Closure {
                            params: vec![],
                            body: Box::new(block),
                        },
                    ));
                }
                "static_initializer" => {
                    if let Some(b) = field(member, "body") {
                        let block = self.block(b);
                        add_static_initializer(c, vec![block], false);
                    }
                }
                "block" => {
                    // An instance initializer: a block wrapped in a block of the same span.
                    let block = self.block(member);
                    c.object_initializers.push(Statement::new(
                        block.span,
                        StatementKind::Block(vec![block]),
                    ));
                }
                k if CLASS_KINDS.contains(&k) => self.class(member, Some(&c.name)),
                _ => {}
            }
        }
    }

    /// Member values of the annotations directly on a declaration.
    fn annotation_values(&self, decl: Node) -> Vec<Expr> {
        let mut out = Vec::new();
        let annotations = children(decl).into_iter().flat_map(|c| {
            if c.kind() == "modifiers" {
                named_children(c)
            } else {
                vec![c]
            }
        });
        for a in annotations.filter(|a| a.kind() == "annotation") {
            for arg in field(a, "arguments")
                .map(named_children)
                .unwrap_or_default()
            {
                let value = match arg.kind() {
                    "assignment_expression" | "element_value_pair" => {
                        field(arg, "right").or_else(|| field(arg, "value"))
                    }
                    _ => Some(arg),
                };
                if let Some(v) = value {
                    out.push(self.expr(v));
                }
            }
        }
        out
    }

    /// Record components become properties (with synthetic backing fields).
    fn record_components(&self, item: Node, c: &mut ClassNode) {
        let Some(list) = field(item, "components") else {
            return;
        };
        for comp in named_children(list)
            .into_iter()
            .filter(|n| n.kind() == "record_component")
        {
            let name = field(comp, "name")
                .map(|n| self.text(n).to_owned())
                .unwrap_or_default();
            let type_name = field(comp, "type")
                .map(|t| self.type_name(t))
                .unwrap_or_default();
            let span = self.span(comp);
            let meta = self.meta(comp, field(comp, "type"));
            c.properties.push(PropertyNode {
                meta: meta.clone(),
                span,
                name: name.clone(),
                initial: None,
            });
            c.fields.push(FieldNode {
                meta: Meta::default(),
                span,
                name,
                type_name,
                initial: None,
                synthetic: true,
            });
        }
    }

    /// An enum constant: a field without initial value (EnumVisitor moves its arguments into the
    /// static initializer), and a class for its body if it has one.
    fn enum_constant(&self, member: Node, c: &mut ClassNode) -> EnumConstant {
        let name = field(member, "name")
            .map(|n| self.text(n).to_owned())
            .unwrap_or_default();
        let args: Vec<Expr> = field(member, "arguments")
            .map(|a| {
                named_children(a)
                    .into_iter()
                    .map(|x| self.expr(x))
                    .collect()
            })
            .unwrap_or_default();
        let mut span = self.span(member);
        // A body masked out before parsing (see lib.rs) is the nearest one after the constant,
        // with only (blanked) space between.
        let end = member.end_byte();
        let start = self
            .enum_bodies
            .borrow()
            .keys()
            .copied()
            .filter(|&s| {
                s >= end
                    && self
                        .pos
                        .rest(end)
                        .get(..s - end)
                        .is_some_and(|g| g.trim().is_empty())
            })
            .min();
        let body = start.and_then(|s| self.enum_bodies.borrow_mut().remove(&s));
        if let Some(mut k) = body {
            // The constant's class `Enum$N`; EnumVisitor's `$INIT` call for this constant goes
            // to it, which the index does not show apart from a call on the enum.
            span = span.to(k.span);
            k.name = self.anonymous_name();
            complete_enum_constant_class(&mut k);
            let slot = self.reserve();
            self.fill(slot, k);
        }
        c.fields.push(FieldNode {
            meta: Meta::default(),
            span,
            name: name.clone(),
            type_name: c.name.clone(),
            initial: None,
            synthetic: false,
        });
        EnumConstant { name, args }
    }

    /// The members Groovy's `EnumVisitor` adds to an enum at CONVERSION.
    fn complete_enum(&self, c: &mut ClassNode, constants: &[EnumConstant]) {
        let none = Span::NONE;
        let enum_name = c.name.clone();
        let var = |name: &str| {
            Expr::new(
                none,
                ExprKind::Variable {
                    name: name.to_owned(),
                },
            )
        };
        let constant = |v: &str| {
            Expr::new(
                none,
                ExprKind::Constant {
                    value: v.to_owned(),
                },
            )
        };
        // A field of the enum (its constants, MIN_VALUE, MAX_VALUE) and `$VALUES`.
        let field_x = || {
            Expr::new(
                none,
                ExprKind::Field {
                    name: String::new(),
                    ty: enum_name.clone(),
                },
            )
        };
        let values_x = || {
            Expr::new(
                none,
                ExprKind::Field {
                    name: String::new(),
                    ty: format!("{enum_name}[]"),
                },
            )
        };
        let ret = |e: Expr| Statement::new(none, StatementKind::Return(e));
        let block = |list: Vec<Statement>| Some(Statement::new(none, StatementKind::Block(list)));
        let this_call = |name: &str| {
            Expr::new(
                none,
                ExprKind::MethodCall {
                    object: bx(var("this")),
                    method: bx(constant(&format!("String:{name}"))),
                    arguments: bx(Expr::new(none, ExprKind::NoArguments)),
                    name: name.to_owned(),
                },
            )
        };
        let has = |name: &str| {
            c.methods
                .iter()
                .any(|m| m.name == name && m.params.is_empty())
        };
        let (has_next, has_previous) = (has("next"), has("previous"));
        let empty = constants.is_empty();
        let mut generated = Vec::new();
        // values(): return $VALUES.clone()
        let clone = Expr::new(
            none,
            ExprKind::MethodCall {
                object: bx(values_x()),
                method: bx(constant("String:clone")),
                arguments: bx(Expr::new(none, ExprKind::NoArguments)),
                name: "clone".into(),
            },
        );
        generated.push(synthetic_method("values", vec![], block(vec![ret(clone)])));
        // next() and previous(), each with one `ordinal` variable node used three times.
        let step = |op: &str, bound: Expr, limit_op: &str, limit: &str| {
            if empty {
                return block(vec![ret(constant("null"))]);
            }
            let ordinal = Rc::new(var("ordinal"));
            let shared = || Expr::new(none, ExprKind::Shared(Rc::clone(&ordinal)));
            let decl = Expr::new(
                none,
                ExprKind::Declaration {
                    meta: Box::new(Meta {
                        type_name: Some("int".into()),
                        ..Meta::default()
                    }),
                    op: "=".into(),
                    left: bx(shared()),
                    right: bx(Expr::new(
                        none,
                        ExprKind::Binary {
                            op: op.into(),
                            left: bx(this_call("ordinal")),
                            right: bx(int_constant(1)),
                        },
                    )),
                },
            );
            let check = Statement::new(
                none,
                StatementKind::If {
                    boolean: Expr::new(
                        none,
                        ExprKind::Boolean(bx(Expr::new(
                            none,
                            ExprKind::Binary {
                                op: limit_op.into(),
                                left: bx(shared()),
                                right: bx(bound),
                            },
                        ))),
                    ),
                    then: Box::new(ret(var(limit))),
                    otherwise: Box::new(Statement::empty()),
                },
            );
            let index = Expr::new(
                none,
                ExprKind::Binary {
                    op: "[".into(),
                    left: bx(values_x()),
                    right: bx(shared()),
                },
            );
            block(vec![
                Statement::new(none, StatementKind::Expression(decl)),
                check,
                ret(index),
            ])
        };
        if !has_next {
            let length = Expr::new(
                none,
                ExprKind::Property {
                    object: bx(values_x()),
                    property: bx(constant("String:length")),
                    name: "length".into(),
                },
            );
            generated.push(synthetic_method(
                "next",
                vec![],
                step("+", length, ">=", "MIN_VALUE"),
            ));
        }
        if !has_previous {
            generated.push(synthetic_method(
                "previous",
                vec![],
                step("-", int_constant(0), "<", "MAX_VALUE"),
            ));
        }
        // valueOf(String name): return Enum.valueOf(Color, name)
        let value_of = Expr::new(
            none,
            ExprKind::StaticMethodCall {
                method: "valueOf".into(),
                arguments: bx(Expr::new(
                    none,
                    ExprKind::ArgumentList(vec![
                        Expr::new(
                            none,
                            ExprKind::Class {
                                type_name: enum_name.clone(),
                            },
                        ),
                        var("name"),
                    ]),
                )),
            },
        );
        generated.push(synthetic_method(
            "valueOf",
            vec![parameter("name", "java.lang.String")],
            block(vec![ret(value_of)]),
        ));
        generated.push(init_method());
        c.methods.extend(generated);
        // The static initializer: each constant from $INIT, then MIN_VALUE, MAX_VALUE, $VALUES.
        let assign = |left: Expr, right: Expr| {
            Statement::new(
                none,
                StatementKind::Expression(Expr::new(
                    none,
                    ExprKind::Binary {
                        op: "=".into(),
                        left: bx(left),
                        right: bx(right),
                    },
                )),
            )
        };
        let mut statements = Vec::new();
        for (i, k) in constants.iter().enumerate() {
            let mut args = vec![
                constant(&format!("String:{}", k.name)),
                constant(&format!("Integer:{i}")),
            ];
            args.extend(k.args.iter().cloned());
            let init = Expr::new(
                none,
                ExprKind::StaticMethodCall {
                    method: "$INIT".into(),
                    arguments: bx(Expr::new(none, ExprKind::ArgumentList(args))),
                },
            );
            statements.push(assign(field_x(), init));
        }
        if !constants.is_empty() {
            statements.push(assign(field_x(), field_x()));
            statements.push(assign(field_x(), field_x()));
            for name in ["MIN_VALUE", "MAX_VALUE"] {
                c.fields.push(FieldNode {
                    meta: Meta::default(),
                    span: none,
                    name: name.into(),
                    type_name: enum_name.clone(),
                    initial: None,
                    synthetic: false,
                });
            }
        }
        let array = Expr::new(
            none,
            ExprKind::Array {
                values: constants.iter().map(|_| field_x()).collect(),
                sizes: vec![],
                element: enum_name.clone(),
                dims: 1,
            },
        );
        statements.push(assign(values_x(), array));
        c.fields.push(FieldNode {
            meta: Meta::default(),
            span: none,
            name: "$VALUES".into(),
            type_name: enum_name,
            initial: None,
            synthetic: true,
        });
        add_static_initializer(c, statements, true);
    }

    /// Types listed under `implements` / `extends` of an interface.
    fn type_list<'t>(&self, list: Node<'t>) -> Vec<Node<'t>> {
        named_children(list)
            .into_iter()
            .flat_map(|n| {
                if n.kind() == "type_list" {
                    named_children(n)
                } else {
                    vec![n]
                }
            })
            .collect()
    }

    /// The type name as written, without generics. Arrays of primitives get the JVM name
    /// (`int[]` is `[I`), as Groovy's `ClassNode.getName()` gives them.
    fn type_name(&self, t: Node) -> String {
        match t.kind() {
            // `int... xs` is an array parameter.
            "varargs_type" => {
                let element = named_children(t)
                    .first()
                    .map(|n| self.type_name(*n))
                    .unwrap_or_default();
                format!("{element}[]")
            }
            "array_type" => {
                let element = named_children(t)
                    .first()
                    .map(|n| self.type_name(*n))
                    .unwrap_or_default();
                let dims = self.text(t).matches('[').count();
                let code = match element.as_str() {
                    "int" => Some("I"),
                    "long" => Some("J"),
                    "boolean" => Some("Z"),
                    "byte" => Some("B"),
                    "char" => Some("C"),
                    "short" => Some("S"),
                    "float" => Some("F"),
                    "double" => Some("D"),
                    _ => None,
                };
                match code {
                    Some(c) => format!("{}{c}", "[".repeat(dims)),
                    None => format!("{element}{}", "[]".repeat(dims)),
                }
            }
            "generic_type" => field(t, "base")
                .or_else(|| named_children(t).first().copied())
                .map(|n| self.type_name(n))
                .unwrap_or_default(),
            _ => self.text(t).to_owned(),
        }
    }

    /// Modifiers, doc comment and declared type of a declaration, as written.
    fn meta(&self, decl: Node, type_node: Option<Node>) -> Meta {
        const WORDS: &[&str] = &[
            "public",
            "protected",
            "private",
            "static",
            "final",
            "abstract",
            "synchronized",
            "transient",
            "volatile",
            "native",
            "strictfp",
            "default",
            "sealed",
            "non-sealed",
            "def",
        ];
        let mut modifiers = Vec::new();
        let mut annotations = Vec::new();
        for c in children(decl) {
            let list = if c.kind() == "modifiers" {
                named_children(c)
            } else {
                vec![c]
            };
            for a in list.into_iter().filter(|a| a.kind() == "annotation") {
                if let Some(n) = field(a, "name") {
                    annotations.push(self.text(n).to_owned());
                }
            }
            if c.kind() == "modifiers" {
                for m in children(c) {
                    let t = self.text(m);
                    if WORDS.contains(&t) {
                        modifiers.push(t.to_owned());
                    }
                }
            } else if WORDS.contains(&c.kind()) {
                modifiers.push(c.kind().to_owned());
            }
        }
        let doc = decl
            .prev_named_sibling()
            .filter(|p| p.kind() == "groovydoc_comment")
            .map(|p| self.text(p).to_owned());
        let type_name = type_node
            .filter(|t| self.text(*t) != "def")
            .map(|t| self.type_name(t));
        let keyword = children(decl)
            .into_iter()
            .find(|c| {
                matches!(
                    c.kind(),
                    "class" | "interface" | "enum" | "trait" | "record" | "@interface"
                )
            })
            .map(|c| c.kind().to_owned());
        let type_params = field(decl, "type_parameters")
            .map(|tp| {
                named_children(tp)
                    .into_iter()
                    .filter(|t| t.kind() == "type_parameter")
                    .map(|t| {
                        let name = field(t, "name")
                            .map(|n| self.text(n).to_owned())
                            .unwrap_or_default();
                        let bound = named_children(t)
                            .into_iter()
                            .find(|b| Some(*b) != field(t, "name") && b.kind() != "annotation")
                            .map(|b| self.type_name(b));
                        (name, bound)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Meta {
            modifiers,
            doc,
            type_name,
            keyword,
            type_params,
            flags: None,
            types: vec![],
            annotations,
        }
    }

    fn has_modifier(&self, decl: Node, words: &[&str]) -> bool {
        children(decl).iter().any(|c| {
            (c.kind() == "modifiers" && children(*c).iter().any(|m| words.contains(&self.text(*m))))
                || words.contains(&c.kind())
        })
    }

    fn field_decl(&self, member: Node, c: &mut ClassNode) {
        let span = self.span(member);
        let type_name = field(member, "type")
            .map(|t| self.type_name(t))
            .unwrap_or_else(|| "java.lang.Object".into());
        let is_property = !self.has_modifier(member, &["private", "public", "protected"]);
        let meta = self.meta(member, field(member, "type"));
        for d in named_children(member)
            .into_iter()
            .filter(|d| d.kind() == "variable_declarator")
        {
            let name = field(d, "name")
                .map(|n| self.text(n).to_owned())
                .unwrap_or_default();
            let initial = field(d, "value").map(|v| self.expr(v));
            if is_property {
                c.properties.push(PropertyNode {
                    meta: meta.clone(),
                    span,
                    name: name.clone(),
                    initial,
                });
                c.fields.push(FieldNode {
                    meta: meta.clone(),
                    span,
                    name,
                    type_name: type_name.clone(),
                    initial: None,
                    synthetic: true,
                });
            } else {
                c.fields.push(FieldNode {
                    meta: meta.clone(),
                    span,
                    name,
                    type_name: type_name.clone(),
                    initial,
                    synthetic: false,
                });
            }
        }
    }

    fn method(&self, item: Node, is_constructor: bool) -> MethodNode {
        let annotation_values = self.annotation_values(item);
        let name = if is_constructor {
            "<init>".to_owned()
        } else {
            field(item, "name")
                .map(|n| self.text(n).to_owned())
                .unwrap_or_default()
        };
        let params = field(item, "parameters")
            .map(|p| self.params(p))
            .unwrap_or_default();
        let body = field(item, "body").and_then(|b| self.statement(b));
        let mut m = MethodNode::new(self.span(item), &name, params, body);
        m.is_constructor = is_constructor;
        m.annotation_values = annotation_values;
        m.meta = self.meta(item, field(item, "return_type"));
        if let Some(t) = field(item, "return_type") {
            m.return_type = self.type_name(t);
        }
        m
    }

    fn params(&self, list: Node) -> Vec<Parameter> {
        named_children(list)
            .into_iter()
            .filter(|p| {
                matches!(
                    p.kind(),
                    "formal_parameter" | "closure_parameter" | "spread_parameter" | "identifier"
                )
            })
            .map(|p| {
                if p.kind() == "identifier" {
                    return Parameter {
                        alias: None,
                        meta: Meta::default(),
                        span: self.span(p),
                        name: self.text(p).to_owned(),
                        type_name: "java.lang.Object".into(),
                        default: None,
                    };
                }
                Parameter {
                    alias: None,
                    meta: self.meta(p, field(p, "type")),
                    span: self.span(p),
                    name: field(p, "name")
                        .map(|n| self.text(n).to_owned())
                        .unwrap_or_default(),
                    type_name: field(p, "type")
                        .map(|t| self.type_name(t))
                        .unwrap_or_else(|| "java.lang.Object".into()),
                    default: field(p, "value")
                        .or_else(|| field(p, "default"))
                        .map(|v| self.expr(v)),
                }
            })
            .collect()
    }

    // ---- statements --------------------------------------------------------------------------

    fn block(&self, n: Node) -> Statement {
        let stmts = self.statements(named_children(n));
        Statement::new(self.span(n), StatementKind::Block(stmts))
    }

    /// Lowers a statement list, joining command-chain continuations.
    fn statements(&self, nodes: Vec<Node>) -> Vec<Statement> {
        let mut out = Vec::new();
        let mut prev = None;
        for n in nodes {
            if !self.merge_command(prev, n, &mut out)
                && let Some(s) = self.statement(n)
            {
                out.push(s);
            }
            prev = Some(n);
        }
        out
    }

    /// tree-sitter splits the command chain `take 2 of "apples"` into two commands on one line;
    /// Groovy reads `take(2).of("apples")`. When `cur` continues `prev` that way, replaces the last
    /// statement of `out` with the joined call and returns true.
    fn merge_command(&self, prev: Option<Node>, cur: Node, out: &mut [Statement]) -> bool {
        let Some(prev) = prev else { return false };
        if self.merge_keyword_member(prev, cur, out) {
            return true;
        }
        if prev.kind() != "command_chain" || cur.kind() != "command_chain" {
            return false;
        }
        let gap = self
            .pos
            .rest(prev.end_byte())
            .get(..cur.start_byte().saturating_sub(prev.end_byte()));
        if !gap.is_some_and(|g| g.chars().all(|c| c == ' ' || c == '\t')) {
            return false;
        }
        let Some(last) = out.last_mut() else {
            return false;
        };
        let StatementKind::Expression(object) = &last.kind else {
            return false;
        };
        let ExprKind::MethodCall {
            method,
            arguments,
            name,
            ..
        } = self.command(cur).kind
        else {
            return false;
        };
        let span = object.span.to(self.span(cur));
        let call = Expr::new(
            span,
            ExprKind::MethodCall {
                object: bx(object.clone()),
                method,
                arguments,
                name,
            },
        );
        *last = Statement::new(span, StatementKind::Expression(call));
        true
    }

    /// A statement, or `None` for nodes that produce none (comments, stray `;`).
    pub fn statement(&self, n: Node) -> Option<Statement> {
        let span = self.span(n);
        let s = match n.kind() {
            "block" => self.block(n),
            "expression_statement" => {
                let inner = named_children(n).into_iter().next()?;
                if inner.kind() == "switch_expression" && !self.is_arrow_switch(inner) {
                    return Some(self.switch_statement(inner));
                }
                let e = self.expr(inner);
                Statement::new(e.span, StatementKind::Expression(e))
            }
            "local_variable_declaration" | "multi_assignment_declaration" => self.declaration(n),
            "return_statement" => {
                let e = named_children(n)
                    .into_iter()
                    .next()
                    .map(|e| self.expr(e))
                    .unwrap_or_else(|| {
                        Expr::new(
                            Span::NONE,
                            ExprKind::Constant {
                                value: "null".into(),
                            },
                        )
                    });
                Statement::new(span, StatementKind::Return(e))
            }
            "if_statement" => {
                let cond = field(n, "condition")
                    .map(|c| self.expr(c))
                    .unwrap_or_else(empty_expr);
                let boolean = Expr::new(cond.span, ExprKind::Boolean(bx(cond)));
                let then = field(n, "consequence")
                    .and_then(|c| self.statement(c))
                    .unwrap_or_else(Statement::empty);
                let otherwise = field(n, "alternative")
                    .and_then(|c| self.statement(c))
                    .unwrap_or_else(Statement::empty);
                Statement::new(
                    span,
                    StatementKind::If {
                        boolean,
                        then: Box::new(then),
                        otherwise: Box::new(otherwise),
                    },
                )
            }
            "for_in_statement" => {
                let collection = field(n, "value")
                    .map(|c| self.expr(c))
                    .unwrap_or_else(empty_expr);
                let body = field(n, "body")
                    .and_then(|c| self.statement(c))
                    .unwrap_or_else(Statement::empty);
                // The loop variable: a parameter at its name, typed if a type is written.
                let variable = field(n, "variable").map(|v| {
                    Box::new(Parameter {
                        alias: None,
                        meta: self.meta(n, field(n, "type")),
                        span: self.span(v),
                        name: self.text(v).to_owned(),
                        type_name: "java.lang.Object".into(),
                        default: None,
                    })
                });
                Statement::new(
                    span,
                    StatementKind::For {
                        collection,
                        body: Box::new(body),
                        variable,
                    },
                )
            }
            "for_statement" => {
                let part = |name: &str| {
                    field(n, name)
                        .map(|e| self.expr(e))
                        .unwrap_or_else(empty_expr)
                };
                let init = match field(n, "init") {
                    Some(i)
                        if matches!(
                            i.kind(),
                            "local_variable_declaration" | "multi_assignment_declaration"
                        ) =>
                    {
                        match self.declaration(i).kind {
                            StatementKind::Expression(e) => e,
                            _ => empty_expr(),
                        }
                    }
                    _ => part("init"),
                };
                let collection = Expr::new(
                    Span::NONE,
                    ExprKind::ClosureList(vec![init, part("condition"), part("update")]),
                );
                let body = field(n, "body")
                    .and_then(|c| self.statement(c))
                    .unwrap_or_else(Statement::empty);
                Statement::new(
                    span,
                    StatementKind::For {
                        collection,
                        body: Box::new(body),
                        variable: None,
                    },
                )
            }
            "do_while_statement" => {
                let cond = field(n, "condition")
                    .map(|c| self.expr(c))
                    .unwrap_or_else(empty_expr);
                let boolean = Expr::new(cond.span, ExprKind::Boolean(bx(cond)));
                let body = field(n, "body")
                    .and_then(|c| self.statement(c))
                    .unwrap_or_else(Statement::empty);
                Statement::new(
                    span,
                    StatementKind::DoWhile {
                        body: Box::new(body),
                        boolean,
                    },
                )
            }
            "while_statement" => {
                let cond = field(n, "condition")
                    .map(|c| self.expr(c))
                    .unwrap_or_else(empty_expr);
                let boolean = Expr::new(cond.span, ExprKind::Boolean(bx(cond)));
                let body = field(n, "body")
                    .and_then(|c| self.statement(c))
                    .unwrap_or_else(Statement::empty);
                Statement::new(
                    span,
                    StatementKind::While {
                        boolean,
                        body: Box::new(body),
                    },
                )
            }
            "labeled_statement" => return field(n, "statement").and_then(|s| self.statement(s)),
            "assert_statement" => {
                let cond = named_children(n)
                    .into_iter()
                    .find(|c| Some(*c) != field(n, "message"))
                    .map(|c| self.expr(c))
                    .unwrap_or_else(empty_expr);
                let boolean = Expr::new(cond.span, ExprKind::Boolean(bx(cond)));
                let message = field(n, "message")
                    .map(|m| self.expr(m))
                    .unwrap_or_else(|| {
                        Expr::new(
                            Span::NONE,
                            ExprKind::Constant {
                                value: "null".into(),
                            },
                        )
                    });
                Statement::new(span, StatementKind::Assert { boolean, message })
            }
            "synchronized_statement" => {
                let expr = field(n, "lock")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let body = field(n, "body")
                    .map(|b| self.block(b))
                    .unwrap_or_else(Statement::empty);
                Statement::new(
                    span,
                    StatementKind::Synchronized {
                        expr,
                        body: Box::new(body),
                    },
                )
            }
            "try_statement" => self.try_statement(n),
            "throw_statement" => {
                let e = named_children(n)
                    .into_iter()
                    .next()
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                Statement::new(span, StatementKind::Throw(e))
            }
            "break_statement" => Statement::new(span, StatementKind::Break),
            "continue_statement" => Statement::new(span, StatementKind::Continue),
            ";" => return None,
            "expression_statement_switch" => return None,
            k if k.ends_with("_comment") => return None,
            _ => {
                let e = self.expr(n);
                Statement::new(e.span, StatementKind::Expression(e))
            }
        };
        Some(s)
    }

    /// `b.` at the end of a line, then a keyword and an argument on the next (`def d`): Groovy
    /// reads the keyword as `b`'s member and the rest as a command call, `b.def(d)`; tree-sitter
    /// reads a field access and a second statement. Replaces the last statement of `out` with
    /// the call and returns true.
    fn merge_keyword_member(&self, prev: Node, cur: Node, out: &mut [Statement]) -> bool {
        if prev.kind() != "expression_statement" || cur.kind() != "expression_statement" {
            return false;
        }
        let Some(access) = named_children(prev).into_iter().next() else {
            return false;
        };
        let (Some(object), Some(member)) = (field(access, "object"), field(access, "field")) else {
            return false;
        };
        if access.kind() != "field_access"
            || !TRAILING_DOT_KEYWORDS.contains(&self.text(member))
            || member.start_position().row == object.end_position().row
            || cur.start_position().row != member.end_position().row
        {
            return false;
        }
        let Some(argument) = named_children(cur).into_iter().next() else {
            return false;
        };
        let Some(last) = out.last_mut() else {
            return false;
        };
        let call = self.keyword_call(
            self.span(access).to(self.span(cur)),
            self.expr(object),
            member,
            self.span(argument),
            vec![self.expr(argument)],
        );
        *last = Statement::new(call.span, StatementKind::Expression(call));
        true
    }

    /// `object.keyword(arguments)`, as Groovy builds the command call.
    fn keyword_call(
        &self,
        span: Span,
        object: Expr,
        member: Node,
        arguments_span: Span,
        arguments: Vec<Expr>,
    ) -> Expr {
        let name = self.text(member).to_owned();
        Expr::new(
            span,
            ExprKind::MethodCall {
                object: bx(object),
                method: bx(Expr::new(
                    self.span(member),
                    ExprKind::Constant {
                        value: format!("String:{name}"),
                    },
                )),
                arguments: bx(Expr::new(arguments_span, ExprKind::ArgumentList(arguments))),
                name,
            },
        )
    }

    /// A declaration typed `a.b.` + keyword across a line break (`b.` then `def c = a.next`):
    /// no type can end in a keyword, so Groovy reads the command call `b.def(c = a.next)`.
    fn keyword_declaration(&self, n: Node) -> Option<Statement> {
        let ty = field(n, "type").filter(|t| t.kind() == "qualified_type")?;
        let segments = named_children(ty);
        let (member, prefix) = segments.split_last()?;
        let before = prefix.last()?;
        if !TRAILING_DOT_KEYWORDS.contains(&self.text(*member))
            || member.start_position().row == before.end_position().row
        {
            return None;
        }
        let declarators: Vec<Node> = named_children(n)
            .into_iter()
            .filter(|d| d.kind() == "variable_declarator")
            .collect();
        let (name, value) = match declarators.as_slice() {
            [] => (field(n, "name")?, field(n, "value")),
            [d] => (field(*d, "name")?, field(*d, "value")),
            _ => return None,
        };
        // the object: `a`, or `a.b` (each path element spans from its dot)
        let mut object = Expr::new(
            self.span(prefix[0]),
            ExprKind::Variable {
                name: self.text(prefix[0]).to_owned(),
            },
        );
        for (i, seg) in prefix.iter().enumerate().skip(1) {
            let dot = self.span(prefix[i - 1]);
            let s = self.span(*seg);
            let from = Span::new(dot.last_line, dot.last_column, s.last_line, s.last_column);
            let name = self.text(*seg).to_owned();
            object = Expr::new(
                from,
                ExprKind::Property {
                    object: bx(object),
                    property: bx(Expr::new(
                        s,
                        ExprKind::Constant {
                            value: format!("String:{name}"),
                        },
                    )),
                    name,
                },
            );
        }
        let variable = Expr::new(
            self.span(name),
            ExprKind::Variable {
                name: self.text(name).to_owned(),
            },
        );
        let (argument, arguments_span) = match value {
            Some(v) => {
                let s = self.span(name).to(self.span(v));
                (
                    Expr::new(
                        s,
                        ExprKind::Binary {
                            op: "=".into(),
                            left: bx(variable),
                            right: bx(self.expr(v)),
                        },
                    ),
                    s,
                )
            }
            None => (variable, self.span(name)),
        };
        let call = self.keyword_call(
            self.span(n),
            object,
            *member,
            arguments_span,
            vec![argument],
        );
        Some(Statement::new(call.span, StatementKind::Expression(call)))
    }

    fn declaration(&self, n: Node) -> Statement {
        if let Some(s) = self.keyword_declaration(n) {
            return s;
        }
        let span = self.span(n);
        if n.kind() == "multi_assignment_declaration" {
            // `def (a, b) = [1, 2]`: the left side is an argument list without a position.
            let vars = named_children(n)
                .into_iter()
                .filter(|d| d.kind() == "variable_declarator")
                .map(|d| {
                    // A typed variable spans its type too (`int x`).
                    let v = field(d, "name").unwrap_or(d);
                    Expr::new(
                        self.span(d),
                        ExprKind::Variable {
                            name: self.text(v).to_owned(),
                        },
                    )
                })
                .collect();
            let types = named_children(n)
                .into_iter()
                .filter(|d| d.kind() == "variable_declarator")
                .map(|d| field(d, "type").map(|t| self.type_name(t)))
                .collect();
            let left = Expr::new(Span::NONE, ExprKind::ArgumentList(vars));
            let right = field(n, "value")
                .map(|v| self.expr(v))
                .unwrap_or_else(empty_expr);
            let e = Expr::new(
                span,
                ExprKind::Declaration {
                    meta: Box::new(Meta {
                        types,
                        ..self.meta(n, None)
                    }),
                    op: "=".into(),
                    left: bx(left),
                    right: bx(right),
                },
            );
            return Statement::new(span, StatementKind::Expression(e));
        }
        let decls: Vec<Node> = named_children(n)
            .into_iter()
            .filter(|d| d.kind() == "variable_declarator")
            .collect();
        let (name_node, value_node) = if let Some(d) = decls.first() {
            (field(*d, "name"), field(*d, "value"))
        } else {
            (field(n, "name"), field(n, "value"))
        };
        let left = name_node
            .map(|v| {
                Expr::new(
                    self.span(v),
                    ExprKind::Variable {
                        name: self.text(v).to_owned(),
                    },
                )
            })
            .unwrap_or_else(empty_expr);
        let right = value_node.map(|v| self.expr(v)).unwrap_or_else(empty_expr);
        let e = Expr::new(
            span,
            ExprKind::Declaration {
                meta: Box::new(self.meta(n, field(n, "type"))),
                op: "=".into(),
                left: bx(left),
                right: bx(right),
            },
        );
        Statement::new(span, StatementKind::Expression(e))
    }

    // ---- switch and try ----------------------------------------------------------------------

    fn is_arrow_switch(&self, n: Node) -> bool {
        field(n, "body").is_some_and(|b| {
            named_children(b).iter().any(|c| {
                c.kind() == "switch_arrow_case"
                    || (c.kind() == "switch_default" && field(*c, "body").is_some())
            })
        })
    }

    /// The span of the `case` keyword, which is all Groovy gives a `CaseStatement`.
    fn keyword_span(&self, n: Node, word: &str) -> Span {
        children(n)
            .into_iter()
            .find(|c| c.kind() == word)
            .map(|c| self.span(c))
            .unwrap_or(Span::NONE)
    }

    /// The values of a case label (`case 1:`, `case String, GString ->`).
    fn case_values<'t>(&self, c: Node<'t>) -> Vec<Node<'t>> {
        let mut cursor = c.walk();
        c.children_by_field_name("value", &mut cursor).collect()
    }

    /// A classic `switch` statement: each case's statements form a block that runs from the first
    /// statement to the start of the line after the last one (Groovy's block ends at the newline).
    fn switch_statement(&self, n: Node) -> Statement {
        let span = self.span(n);
        let expr = field(n, "value")
            .map(|e| self.expr(e))
            .unwrap_or_else(empty_expr);
        let mut cases = Vec::new();
        let mut default = Statement::empty();
        for c in field(n, "body").map(named_children).unwrap_or_default() {
            let values = self.case_values(c);
            let stmts: Vec<Node> = named_children(c)
                .into_iter()
                .filter(|s| !values.contains(s))
                .collect();
            let body: Vec<Statement> = self.statements(stmts.clone());
            let block_span = match (body.first(), stmts.last()) {
                (Some(first), Some(last)) => first.span.to(self.through_separators(*last)),
                _ => Span::NONE,
            };
            let block = Statement::new(block_span, StatementKind::Block(body));
            if c.kind() == "switch_default" {
                default = block;
                continue;
            }
            let case_span = self.keyword_span(c, "case");
            let last = values.len().saturating_sub(1);
            let mut block = Some(block);
            for (i, v) in values.iter().enumerate() {
                let body = if i == last {
                    block.take().unwrap_or_else(Statement::empty)
                } else {
                    Statement::empty()
                };
                cases.push(Statement::new(
                    case_span,
                    StatementKind::Case {
                        expr: self.expr(*v),
                        body: Box::new(body),
                    },
                ));
            }
        }
        Statement::new(
            span,
            StatementKind::Switch {
                expr,
                cases,
                default: Box::new(default),
            },
        )
    }

    /// The end of `n` extended over the statement separators after it (newlines and `;`, up to
    /// the next token), the way Groovy's block rules end at their last `sep` token.
    fn through_separators(&self, n: Node) -> Span {
        let end = self.span(n);
        let rest = self.pos.rest(n.end_byte());
        let mut last_sep = None;
        for (i, c) in rest.char_indices() {
            match c {
                '\n' | ';' => last_sep = Some(i + c.len_utf8()),
                ' ' | '\t' | '\r' => {}
                _ => break,
            }
        }
        match last_sep {
            Some(len) => {
                let (line, column) = self.pos.at(n.end_byte() + len);
                Span {
                    last_line: line,
                    last_column: column,
                    ..end
                }
            }
            None => end,
        }
    }

    /// `switch (v) { case X -> a ... }` as an expression: Groovy turns it into
    /// `{ -> def __$$sevN = v; switch (__$$sevN) { case X: return a ... } }.call()`.
    fn switch_expression(&self, n: Node) -> Expr {
        let span = self.span(n);
        let seq = self.switch_seq.get();
        self.switch_seq.set(seq + 1);
        let var = format!("__$$sev{seq}");
        let none = Span::NONE;
        let value = field(n, "value")
            .map(|e| self.expr(e))
            .unwrap_or_else(empty_expr);
        let decl = Expr::new(
            none,
            ExprKind::Declaration {
                meta: Box::default(),
                op: "=".into(),
                left: bx(Expr::new(none, ExprKind::Variable { name: var.clone() })),
                right: bx(value),
            },
        );
        let mut cases = Vec::new();
        let mut default = Statement::empty();
        for c in field(n, "body").map(named_children).unwrap_or_default() {
            let block = field(c, "body")
                .map(|b| self.arrow_body(b))
                .unwrap_or_else(Statement::empty);
            if c.kind() == "switch_default" {
                default = block;
                continue;
            }
            let case_span = self.keyword_span(c, "case");
            let values = self.case_values(c);
            let last = values.len().saturating_sub(1);
            let mut block = Some(block);
            for (i, v) in values.iter().enumerate() {
                let body = if i == last {
                    block.take().unwrap_or_else(Statement::empty)
                } else {
                    Statement::empty()
                };
                cases.push(Statement::new(
                    case_span,
                    StatementKind::Case {
                        expr: self.expr(*v),
                        body: Box::new(body),
                    },
                ));
            }
        }
        let switch = Statement::new(
            span,
            StatementKind::Switch {
                expr: Expr::new(none, ExprKind::Variable { name: var }),
                cases,
                default: Box::new(default),
            },
        );
        let body = Statement::new(
            none,
            StatementKind::Block(vec![
                Statement::new(none, StatementKind::Expression(decl)),
                switch,
            ]),
        );
        let closure = Expr::new(
            span,
            ExprKind::Closure {
                params: vec![],
                body: Box::new(body),
            },
        );
        let method = Expr::new(
            none,
            ExprKind::Constant {
                value: "String:call".into(),
            },
        );
        let arguments = Expr::new(none, ExprKind::NoArguments);
        Expr::new(
            span,
            ExprKind::MethodCall {
                object: bx(closure),
                method: bx(method),
                arguments: bx(arguments),
                name: "call".into(),
            },
        )
    }

    /// The body of an arrow case: its statements, the last expression returned, in a block that
    /// spans the statements.
    fn arrow_body(&self, b: Node) -> Statement {
        let nodes = if b.kind() == "block" {
            named_children(b)
        } else {
            vec![b]
        };
        let mut stmts: Vec<Statement> = self.statements(nodes);
        if let Some(last) = stmts.pop() {
            stmts.push(match last.kind {
                StatementKind::Expression(e) => Statement::new(e.span, StatementKind::Return(e)),
                other => Statement::new(last.span, other),
            });
        }
        let block_span = match (stmts.first(), stmts.last()) {
            (Some(a), Some(z)) => a.span.to(z.span),
            _ => Span::NONE,
        };
        Statement::new(block_span, StatementKind::Block(stmts))
    }

    fn try_statement(&self, n: Node) -> Statement {
        let span = self.span(n);
        let body = field(n, "body")
            .map(|b| self.block(b))
            .unwrap_or_else(Statement::empty);
        let mut catches = Vec::new();
        let mut finally = Statement::empty();
        for c in named_children(n) {
            match c.kind() {
                "catch_clause" => {
                    let block = Box::new(
                        field(c, "body")
                            .map(|b| self.block(b))
                            .unwrap_or_else(Statement::empty),
                    );
                    // One catch per caught type, each declaring the variable with that type.
                    let param = field(c, "parameter");
                    let name = param
                        .and_then(|p| field(p, "name"))
                        .map(|n| self.text(n).to_owned())
                        .unwrap_or_default();
                    let types: Vec<String> = param
                        .and_then(|p| field(p, "type"))
                        .map(|t| {
                            if t.kind() == "multi_type" {
                                named_children(t)
                                    .into_iter()
                                    .map(|x| self.type_name(x))
                                    .collect()
                            } else {
                                vec![self.type_name(t)]
                            }
                        })
                        .unwrap_or_else(|| vec!["java.lang.Exception".into()]);
                    for ty in types {
                        // Groovy gives the caught variable no position.
                        let _ = param;
                        let param = Parameter {
                            alias: None,
                            meta: Meta {
                                type_name: Some(ty.clone()),
                                ..Meta::default()
                            },
                            span: Span::NONE,
                            name: name.clone(),
                            type_name: ty,
                            default: None,
                        };
                        catches.push(Statement::new(
                            self.span(c),
                            StatementKind::Catch {
                                body: Box::new(block.as_ref().clone()),
                                param: Box::new(param),
                            },
                        ));
                    }
                }
                "finally_clause" => {
                    // Groovy wraps the finally block in a block that starts at `finally`.
                    let inner = field(c, "body")
                        .map(|b| self.block(b))
                        .unwrap_or_else(Statement::empty);
                    finally = Statement::new(self.span(c), StatementKind::Block(vec![inner]));
                }
                _ => {}
            }
        }
        let resources: Vec<Node> = field(n, "resources")
            .map(|r| {
                named_children(r)
                    .into_iter()
                    .filter(|x| x.kind() == "resource")
                    .collect()
            })
            .unwrap_or_default();
        if resources.is_empty() {
            return Statement::new(
                span,
                StatementKind::TryCatch {
                    body: Box::new(body),
                    catches,
                    finally: Box::new(finally),
                },
            );
        }
        // try-with-resources: Groovy's TryWithResourcesASTTransformation, run while building the
        // AST, nests one generated try per resource.
        let mut inner = body;
        for r in resources.iter().rev() {
            inner = self.resource_try(*r, inner);
        }
        if catches.is_empty() && matches!(finally.kind, StatementKind::Empty) {
            return Statement { span, ..inner };
        }
        let wrapped = Statement::new(span, StatementKind::Block(vec![inner]));
        Statement::new(
            span,
            StatementKind::TryCatch {
                body: Box::new(wrapped),
                catches,
                finally: Box::new(finally),
            },
        )
    }

    /// One resource of a try-with-resources, wrapping `body`.
    fn resource_try(&self, r: Node, body: Statement) -> Statement {
        let none = Span::NONE;
        let seq = self.resource_seq.get();
        self.resource_seq.set(seq + 1);
        let primary = format!("__$$primaryExc{seq}");
        let t = format!("__$$t{seq}");
        let suppressed = format!("__$$suppressedExc{seq}");
        let var = |name: &str| {
            Expr::new(
                none,
                ExprKind::Variable {
                    name: name.to_owned(),
                },
            )
        };
        let stmt = |e: Expr| Statement::new(none, StatementKind::Expression(e));
        let null = || {
            Expr::new(
                none,
                ExprKind::Constant {
                    value: "null".into(),
                },
            )
        };
        let name = field(r, "name")
            .map(|v| self.text(v).to_owned())
            .unwrap_or_default();
        let resource_decl = {
            let left = field(r, "name")
                .map(|v| Expr::new(self.span(v), ExprKind::Variable { name: name.clone() }))
                .unwrap_or_else(empty_expr);
            let right = field(r, "value")
                .map(|v| self.expr(v))
                .unwrap_or_else(empty_expr);
            let e = Expr::new(
                self.span(r),
                ExprKind::Declaration {
                    meta: Box::default(),
                    op: "=".into(),
                    left: bx(left),
                    right: bx(right),
                },
            );
            Statement::new(self.span(r), StatementKind::Expression(e))
        };
        let primary_decl = stmt(Expr::new(
            none,
            ExprKind::Declaration {
                meta: Box::new(Meta {
                    type_name: Some("java.lang.Throwable".into()),
                    ..Meta::default()
                }),
                op: "=".into(),
                left: bx(var(&primary)),
                right: bx(null()),
            },
        ));
        let close = || {
            Expr::new(
                none,
                ExprKind::MethodCall {
                    object: bx(var(&name)),
                    method: bx(Expr::new(
                        none,
                        ExprKind::Constant {
                            value: "String:close".into(),
                        },
                    )),
                    arguments: bx(Expr::new(none, ExprKind::ArgumentList(vec![]))),
                    name: "close".into(),
                },
            )
        };
        let catch_block = Statement::new(
            none,
            StatementKind::Block(vec![
                stmt(Expr::new(
                    none,
                    ExprKind::Binary {
                        op: "=".into(),
                        left: bx(var(&primary)),
                        right: bx(var(&t)),
                    },
                )),
                Statement::new(none, StatementKind::Throw(var(&t))),
            ]),
        );
        let add_suppressed = stmt(Expr::new(
            none,
            ExprKind::MethodCall {
                object: bx(var(&primary)),
                method: bx(Expr::new(
                    none,
                    ExprKind::Constant {
                        value: "String:addSuppressed".into(),
                    },
                )),
                arguments: bx(Expr::new(
                    none,
                    ExprKind::ArgumentList(vec![var(&suppressed)]),
                )),
                name: "addSuppressed".into(),
            },
        ));
        let guarded_close = Statement::new(
            none,
            StatementKind::TryCatch {
                body: Box::new(Statement::new(
                    none,
                    StatementKind::Block(vec![stmt(close())]),
                )),
                catches: vec![Statement::new(
                    none,
                    StatementKind::Catch {
                        body: Box::new(Statement::new(
                            none,
                            StatementKind::Block(vec![add_suppressed]),
                        )),
                        param: Box::new(throwable(&suppressed)),
                    },
                )],
                finally: Box::new(Statement::empty()),
            },
        );
        let check = Statement::new(
            none,
            StatementKind::If {
                boolean: Expr::new(
                    none,
                    ExprKind::Boolean(bx(Expr::new(
                        none,
                        ExprKind::Binary {
                            op: "!=".into(),
                            left: bx(var(&primary)),
                            right: bx(null()),
                        },
                    ))),
                ),
                then: Box::new(guarded_close),
                otherwise: Box::new(stmt(close())),
            },
        );
        let finally = Statement::new(
            none,
            StatementKind::Block(vec![Statement::new(
                none,
                StatementKind::Block(vec![check]),
            )]),
        );
        let generated_try = Statement::new(
            none,
            StatementKind::TryCatch {
                body: Box::new(body),
                catches: vec![Statement::new(
                    none,
                    StatementKind::Catch {
                        body: Box::new(catch_block),
                        param: Box::new(throwable(&t)),
                    },
                )],
                finally: Box::new(finally),
            },
        );
        Statement::new(
            self.span(r),
            StatementKind::Block(vec![resource_decl, primary_decl, generated_try]),
        )
    }

    // ---- expressions -------------------------------------------------------------------------

    pub fn expr(&self, n: Node) -> Expr {
        let span = self.span(n);
        let kind = match n.kind() {
            "identifier" => ExprKind::Variable {
                name: self.text(n).trim_start_matches('$').to_owned(),
            },
            "this" | "super" => ExprKind::Variable {
                name: self.text(n).to_owned(),
            },
            "number_literal" => ExprKind::Constant {
                value: number_value(self.text(n)),
            },
            "boolean_literal" | "true" | "false" => ExprKind::Constant {
                value: format!("Boolean:{}", self.text(n)),
            },
            "null_literal" | "null" => ExprKind::Constant {
                value: "null".into(),
            },
            "string_literal" => return self.string(n),
            "parenthesized_expression" => {
                // Groovy widens the inner expression to include the parentheses.
                let inner = named_children(n)
                    .into_iter()
                    .next()
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                return Expr { span, ..inner };
            }
            "spaceship_expression" | "power_expression" | "identity_expression" => {
                let op = field(n, "operator")
                    .map(|o| self.text(o).to_owned())
                    .unwrap_or_else(|| self.operator(n));
                let left = field(n, "left")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let right = field(n, "right")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Binary {
                    op,
                    left: bx(left),
                    right: bx(right),
                }
            }
            "regex_find_expression" | "regex_match_expression" => {
                let op = self.operator(n);
                let left = field(n, "subject")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let right = field(n, "pattern")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Binary {
                    op,
                    left: bx(left),
                    right: bx(right),
                }
            }
            "membership_expression" => {
                let op = field(n, "operator")
                    .map(|o| self.text(o).to_owned())
                    .unwrap_or_default();
                let left = field(n, "element")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let right = field(n, "collection")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Binary {
                    op,
                    left: bx(left),
                    right: bx(right),
                }
            }
            "instanceof_expression" => {
                let negated = self.text(n).contains("!instanceof");
                let op = if negated { "!instanceof" } else { "instanceof" }.to_owned();
                let left = field(n, "value")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let right = field(n, "type")
                    .map(|t| {
                        Expr::new(
                            self.span(t),
                            ExprKind::Class {
                                type_name: self.type_name(t),
                            },
                        )
                    })
                    .unwrap_or_else(empty_expr);
                ExprKind::Binary {
                    op,
                    left: bx(left),
                    right: bx(right),
                }
            }
            "cast_expression" | "parenthesized_type_cast" => {
                let type_name = field(n, "type")
                    .map(|t| self.type_name(t))
                    .unwrap_or_default();
                let expr = field(n, "value")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Cast {
                    type_name,
                    expr: bx(expr),
                }
            }
            "array_creation_expression" => {
                let mut cursor = n.walk();
                let sizes: Vec<Expr> = n
                    .children_by_field_name("dimensions", &mut cursor)
                    .filter(|d| d.kind() == "dimensions_expr")
                    .filter_map(|d| named_children(d).into_iter().next())
                    .map(|e| self.expr(e))
                    .collect();
                let values = field(n, "value")
                    .map(|v| {
                        named_children(v)
                            .into_iter()
                            .map(|e| self.expr(e))
                            .collect()
                    })
                    .unwrap_or_default();
                let element = field(n, "type")
                    .map(|t| self.type_name(t))
                    .unwrap_or_default();
                let mut cursor = n.walk();
                let dims = n
                    .children_by_field_name("dimensions", &mut cursor)
                    .map(|d| self.text(d).matches('[').count())
                    .sum::<usize>()
                    .max(1);
                ExprKind::Array {
                    values,
                    sizes,
                    element,
                    dims,
                }
            }
            "map_literal" => ExprKind::Map(
                named_children(n)
                    .into_iter()
                    .map(|e| {
                        if e.kind() == "spread_map_entry" {
                            let inner = field(e, "value")
                                .map(|v| self.expr(v))
                                .unwrap_or_else(empty_expr);
                            let key = Expr::new(self.span(e), ExprKind::SpreadMap(bx(inner)));
                            Expr::new(
                                self.span(e),
                                ExprKind::MapEntry {
                                    key: bx(key),
                                    value: bx(empty_expr()),
                                },
                            )
                        } else {
                            self.map_entry(e)
                        }
                    })
                    .collect(),
            ),
            "switch_expression" => return self.switch_expression(n),
            "multi_assignment_expression" => {
                // `(a, b) = [b, a]`: a tuple (with its parentheses) assigned from the value.
                let mut cursor = n.walk();
                let names: Vec<Node> = n.children_by_field_name("name", &mut cursor).collect();
                let vars = names
                    .iter()
                    .map(|v| {
                        Expr::new(
                            self.span(*v),
                            ExprKind::Variable {
                                name: self.text(*v).to_owned(),
                            },
                        )
                    })
                    .collect();
                let value = field(n, "value");
                let tuple_end = children(n)
                    .into_iter()
                    .find(|c| c.kind() == ")")
                    .map(|c| self.span(c));
                let tuple_span = tuple_end.map(|e| span.to(e)).unwrap_or(span);
                let left = Expr::new(tuple_span, ExprKind::Tuple(vars));
                let right = value.map(|v| self.expr(v)).unwrap_or_else(empty_expr);
                ExprKind::Binary {
                    op: "=".into(),
                    left: bx(left),
                    right: bx(right),
                }
            }
            "lambda_expression" => {
                let params = match field(n, "parameters") {
                    Some(p) if p.kind() == "identifier" => vec![Parameter {
                        alias: None,
                        meta: Meta::default(),
                        span: self.span(p),
                        name: self.text(p).to_owned(),
                        type_name: "java.lang.Object".into(),
                        default: None,
                    }],
                    Some(p) => self.params(p),
                    None => vec![],
                };
                // An expression body is a bare expression statement; a block keeps its braces.
                let body = field(n, "body")
                    .and_then(|b| self.statement(b))
                    .unwrap_or_else(Statement::empty);
                ExprKind::Lambda {
                    params,
                    body: Box::new(body),
                }
            }
            "unary_expression" => {
                let inner = field(n, "operand")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                match field(n, "operator").map(|o| self.text(o)) {
                    Some("!") => ExprKind::Not(bx(inner)),
                    Some("-") => ExprKind::UnaryMinus(bx(inner)),
                    Some("+") => ExprKind::UnaryPlus(bx(inner)),
                    _ => ExprKind::BitwiseNegation(bx(inner)),
                }
            }
            "elvis_expression" => {
                let value = field(n, "value")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let otherwise = field(n, "default")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Elvis {
                    value: bx(value),
                    otherwise: bx(otherwise),
                }
            }
            "binary_expression" | "assignment_expression" => {
                let op = field(n, "operator")
                    .map(|o| self.text(o).to_owned())
                    .unwrap_or_else(|| self.operator(n));
                let left = field(n, "left")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let right = field(n, "right")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Binary {
                    op,
                    left: bx(left),
                    right: bx(right),
                }
            }
            k if PATH_KINDS.contains(&k) => {
                return self.chain(n, true);
            }
            "command_chain" => return self.command(n),
            "object_creation_expression" => {
                let mut type_name = field(n, "type")
                    .map(|t| self.type_name(t))
                    .unwrap_or_default();
                let mut type_span = field(n, "type").map_or(Span::NONE, |t| self.span(t));
                if let Some(body) = field(n, "body") {
                    type_span = self.span(body);
                    // `new T() { ... }`: an anonymous inner class `Outer$N`, spanning its body,
                    // with `T` as its written supertype.
                    let name = self.anonymous_name();
                    let mut k = ClassNode::new(self.span(body), ClassKind::Inner, name.clone());
                    k.super_class = field(n, "type").map(|t| TypeRef {
                        span: self.span(t),
                        name: type_name.clone(),
                    });
                    let slot = self.reserve();
                    self.enclosing.borrow_mut().push(name.clone());
                    self.members(body, &mut k, "", false);
                    self.enclosing.borrow_mut().pop();
                    self.fill(slot, k);
                    type_name = name;
                }
                // Groovy gives an empty constructor argument list `()` no position.
                let arguments = field(n, "arguments")
                    .map(|a| self.arguments(a))
                    .map(|a| {
                        if matches!(&a.kind, ExprKind::ArgumentList(list) if list.is_empty()) {
                            Expr {
                                span: Span::NONE,
                                ..a
                            }
                        } else {
                            a
                        }
                    })
                    .unwrap_or_else(|| Expr::new(Span::NONE, ExprKind::ArgumentList(vec![])));
                ExprKind::ConstructorCall {
                    type_name,
                    arguments: bx(arguments),
                    special: None,
                    type_span,
                }
            }
            "update_expression" | "unary_update_expression" => {
                let inner = field(n, "operand")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let prefix = children(n).first().is_some_and(|c| !c.is_named());
                if prefix {
                    ExprKind::Prefix(bx(inner))
                } else {
                    ExprKind::Postfix(bx(inner))
                }
            }
            "list_literal" => ExprKind::List(
                named_children(n)
                    .into_iter()
                    .map(|e| self.expr(e))
                    .collect(),
            ),
            "range_expression" => {
                let from = field(n, "start")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let to = field(n, "end")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Range {
                    from: bx(from),
                    to: bx(to),
                }
            }
            "ternary_expression" => {
                let cond = field(n, "condition")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let boolean = Expr::new(cond.span, ExprKind::Boolean(bx(cond)));
                let then = field(n, "consequence")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let otherwise = field(n, "alternative")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                ExprKind::Ternary {
                    boolean: bx(boolean),
                    then: bx(then),
                    otherwise: bx(otherwise),
                }
            }
            "closure" => {
                let params = named_children(n)
                    .into_iter()
                    .find(|c| c.kind() == "closure_parameters")
                    .map(|p| self.params(p))
                    .unwrap_or_default();
                let nodes: Vec<Node> = named_children(n)
                    .into_iter()
                    .filter(|c| c.kind() != "closure_parameters")
                    .collect();
                let stmts: Vec<Statement> = self.statements(nodes.clone());
                // The closure's block spans its statements and the separators after them, not
                // the braces.
                let block_span = match (stmts.first(), nodes.last()) {
                    (Some(a), Some(last)) => a.span.to(self.through_separators(*last)),
                    _ => Span::NONE,
                };
                let body = Statement::new(block_span, StatementKind::Block(stmts));
                ExprKind::Closure {
                    params,
                    body: Box::new(body),
                }
            }
            _ => ExprKind::Variable {
                name: format!("<unsupported {}>", n.kind()),
            },
        };
        Expr::new(span, kind)
    }

    /// The operator token of a binary node without an `operator` field.
    fn operator(&self, n: Node) -> String {
        children(n)
            .into_iter()
            .find(|c| !c.is_named())
            .map(|c| self.text(c).to_owned())
            .unwrap_or_default()
    }

    fn arguments(&self, list: Node) -> Expr {
        let items = named_children(list);
        if !items.is_empty() && items.iter().all(|a| a.kind() == "named_argument") {
            // `f(a: 1, b: 2)`: a tuple holding one named-argument map.
            let entries: Vec<Expr> = items.iter().map(|a| self.map_entry(*a)).collect();
            let named_span = entries[0].span.to(entries[entries.len() - 1].span);
            let named = Expr::new(named_span, ExprKind::NamedArgumentList(entries));
            return Expr::new(self.span(list), ExprKind::Tuple(vec![named]));
        }
        let args = items.into_iter().map(|a| self.expr(a)).collect();
        Expr::new(self.span(list), ExprKind::ArgumentList(args))
    }

    /// `key: value`; a plain identifier key is the string constant of its name.
    fn map_entry(&self, n: Node) -> Expr {
        let key = match field(n, "key") {
            Some(k) if k.kind() == "identifier" => Expr::new(
                self.span(k),
                ExprKind::Constant {
                    value: format!("String:{}", self.text(k)),
                },
            ),
            Some(k) => self.expr(k),
            None => empty_expr(),
        };
        let value = field(n, "value")
            .map(|v| self.expr(v))
            .unwrap_or_else(empty_expr);
        Expr::new(
            self.span(n),
            ExprKind::MapEntry {
                key: bx(key),
                value: bx(value),
            },
        )
    }

    /// Lowers the object of a path element: itself a path element when it is one, so that only
    /// the outermost node of a path gets the whole path's span.
    fn object(&self, n: Option<Node>) -> Expr {
        match n {
            Some(o) if PATH_KINDS.contains(&o.kind()) => self.chain(o, false),
            Some(o) => self.expr(o),
            None => empty_expr(),
        }
    }

    /// The span from the first unnamed token of `n` that is one of `tokens` to the end of `n`.
    fn span_from_token(&self, n: Node, tokens: &[&str]) -> Span {
        children(n)
            .into_iter()
            .find(|c| !c.is_named() && tokens.contains(&c.kind()))
            .map(|t| self.span(t).to(self.span(n)))
            .unwrap_or_else(|| self.span(n))
    }

    /// `object<op>name` of a property-like path element: the object, the name constant, the name,
    /// and the element's span (from the operator token).
    fn member(&self, n: Node) -> (Expr, Expr, String, Span) {
        let object = self.object(field(n, "object").or_else(|| field(n, "target")));
        let m = field(n, "field")
            .or_else(|| field(n, "property"))
            .or_else(|| field(n, "method"))
            .or_else(|| field(n, "name"));
        let name = m.map(|m| self.text(m).to_owned()).unwrap_or_default();
        let constant = Expr::new(
            m.map(|m| self.span(m)).unwrap_or(Span::NONE),
            ExprKind::Constant {
                value: format!("String:{name}"),
            },
        );
        let element = self.span_from_token(n, MEMBER_TOKENS);
        (object, constant, name, element)
    }

    /// A path element: `a.b`, `a?.b`, `a*.b`, `a.@b`, `a.&b`, `A::b`, `a[i]`, `a?[i]`, `f(x)`,
    /// `a.f(x)`, `a.f { }`. Groovy configures each node of a path from its own element (`.b`,
    /// `[i]`, `(x)`, the trailing closure) and then gives the outermost node the whole path's span.
    fn chain(&self, n: Node, outermost: bool) -> Expr {
        let whole = self.span(n);
        if n.kind() == "method_invocation"
            && let Some(f) = field(n, "function")
            && matches!(self.text(f), "this" | "super")
        {
            // `this(...)` / `super(...)` in a constructor is a constructor call.
            let arguments = field(n, "arguments")
                .map(|a| self.arguments(a))
                .unwrap_or_else(|| Expr::new(Span::NONE, ExprKind::ArgumentList(vec![])));
            let special = if self.text(f) == "this" {
                "this"
            } else {
                "super"
            };
            return Expr::new(
                whole,
                ExprKind::ConstructorCall {
                    type_name: "java.lang.Object".into(),
                    arguments: bx(arguments),
                    special: Some(special),
                    type_span: Span::NONE,
                },
            );
        }
        let (element, kind) = match n.kind() {
            "field_access" | "safe_navigation_expression" | "spread_dot_expression" => {
                let (object, property, name, element) = self.member(n);
                (
                    element,
                    ExprKind::Property {
                        object: bx(object),
                        property: bx(property),
                        name,
                    },
                )
            }
            "direct_field_access_expression"
            | "safe_direct_field_access_expression"
            | "spread_direct_field_access_expression"
            | "safe_chain_direct_field_access_expression" => {
                let (object, property, name, element) = self.member(n);
                (
                    element,
                    ExprKind::Attribute {
                        object: bx(object),
                        property: bx(property),
                        name,
                    },
                )
            }
            "method_pointer_expression" => {
                let (object, method, _, element) = self.member(n);
                (
                    element,
                    ExprKind::MethodPointer {
                        expr: bx(object),
                        method: bx(method),
                    },
                )
            }
            "method_reference_expression" => {
                let (object, method, _, element) = self.member(n);
                (
                    element,
                    ExprKind::MethodReference {
                        expr: bx(object),
                        method: bx(method),
                    },
                )
            }
            "subscript_expression" | "safe_subscript_expression" => {
                let object = self.object(field(n, "object"));
                let index = field(n, "index")
                    .map(|e| self.expr(e))
                    .unwrap_or_else(empty_expr);
                let op = if n.kind() == "safe_subscript_expression" {
                    "?["
                } else {
                    "["
                };
                (
                    self.span_from_token(n, &["[", "?["]),
                    ExprKind::Binary {
                        op: op.into(),
                        left: bx(object),
                        right: bx(index),
                    },
                )
            }
            _ => {
                let args_node = field(n, "arguments");
                let closure = field(n, "closure");
                let mut arguments = args_node
                    .map(|a| self.arguments(a))
                    .unwrap_or_else(|| Expr::new(Span::NONE, ExprKind::ArgumentList(vec![])));
                if let Some(c) = closure {
                    // `f(x) { }`: the closure joins the arguments; the list keeps the span of
                    // `(x)`, or the closure's when there are no parentheses.
                    let c = self.expr(c);
                    if args_node.is_none() {
                        arguments.span = c.span;
                    }
                    if let ExprKind::ArgumentList(list) = &mut arguments.kind {
                        list.push(c);
                    }
                }
                let args_span = arguments.span;
                let (object, method, name) = match field(n, "function") {
                    Some(f) if PROPERTY_KINDS.contains(&f.kind()) => {
                        let (object, method, name, _) = self.member(f);
                        (object, method, name)
                    }
                    Some(f) => {
                        let name = self.text(f).to_owned();
                        let this = Expr::new(
                            self.span(f).start_only(),
                            ExprKind::Variable {
                                name: "this".into(),
                            },
                        );
                        let method = Expr::new(
                            self.span(f),
                            ExprKind::Constant {
                                value: format!("String:{name}"),
                            },
                        );
                        (this, method, name)
                    }
                    None => (empty_expr(), empty_expr(), String::new()),
                };
                (
                    args_span,
                    ExprKind::MethodCall {
                        object: bx(object),
                        method: bx(method),
                        arguments: bx(arguments),
                        name,
                    },
                )
            }
        };
        Expr::new(if outermost { whole } else { element }, kind)
    }

    /// `println x`: a call without parentheses.
    fn command(&self, n: Node) -> Expr {
        let span = self.span(n);
        let receiver = field(n, "receiver");
        let args: Vec<Node> = {
            let mut cursor = n.walk();
            n.children_by_field_name("argument", &mut cursor).collect()
        };
        let name = receiver
            .map(|r| self.text(r).to_owned())
            .unwrap_or_default();
        let this = Expr::new(
            receiver
                .map(|r| self.span(r).start_only())
                .unwrap_or(Span::NONE),
            ExprKind::Variable {
                name: "this".into(),
            },
        );
        let method = Expr::new(
            receiver.map(|r| self.span(r)).unwrap_or(Span::NONE),
            ExprKind::Constant {
                value: format!("String:{name}"),
            },
        );
        let arg_span = match (args.first(), args.last()) {
            (Some(a), Some(b)) => self.span(*a).to(self.span(*b)),
            _ => Span::NONE,
        };
        let arguments = if !args.is_empty() && args.iter().all(|a| a.kind() == "named_argument") {
            // `move to: "left", by: 3`: a tuple holding one named-argument map, both spanning
            // the arguments.
            let entries = args.iter().map(|a| self.map_entry(*a)).collect();
            let named = Expr::new(arg_span, ExprKind::NamedArgumentList(entries));
            Expr::new(arg_span, ExprKind::Tuple(vec![named]))
        } else {
            Expr::new(
                arg_span,
                ExprKind::ArgumentList(args.into_iter().map(|a| self.expr(a)).collect()),
            )
        };
        Expr::new(
            span,
            ExprKind::MethodCall {
                object: bx(this),
                method: bx(method),
                arguments: bx(arguments),
                name,
            },
        )
    }

    fn string(&self, n: Node) -> Expr {
        let span = self.span(n);
        let raw = self.text(n);
        let parts = named_children(n);
        let interpolations: Vec<Node> = parts
            .iter()
            .copied()
            .filter(|p| p.kind().starts_with("gstring_"))
            .collect();
        if interpolations.is_empty() {
            // Groovy's lexer turns CRLF line ends inside strings into LF.
            let inner = strip_delimiters(raw).replace("\r\n", "\n");
            let value = string_value(raw, &inner);
            return Expr::new(
                span,
                ExprKind::Constant {
                    value: format!("String:{value}"),
                },
            );
        }
        // Groovy's lexer splits a GString into tokens that end at each `$` (GStringBegin,
        // GStringPart) and a last one up to the closing quote (GStringEnd); the string constants
        // take those tokens' spans, measured on one line even when the token spans several.
        let lit_end = n.end_byte();
        let mut strings = Vec::new();
        let mut values = Vec::new();
        let mut seg_start = n.start_byte();
        let mut text = String::new();
        for p in &parts {
            if p.kind().starts_with("gstring_") {
                let dollar = p.start_byte();
                strings.push(Expr::new(
                    self.pos.gstring_token(seg_start, dollar + 1),
                    ExprKind::Constant {
                        value: format!("String:{}", string_value(raw, &text)),
                    },
                ));
                text.clear();
                values.push(self.interpolation(*p));
                seg_start = p.end_byte();
            } else {
                text.push_str(&self.text(*p).replace("\r\n", "\n"));
            }
        }
        strings.push(Expr::new(
            self.pos.gstring_token(seg_start, lit_end),
            ExprKind::Constant {
                value: format!("String:{}", string_value(raw, &text)),
            },
        ));
        Expr::new(span, ExprKind::GString { strings, values })
    }

    /// The value of `$x`, `$a.b` or `${expr}`. `${-> x}` is a closure.
    fn interpolation(&self, p: Node) -> Expr {
        if p.kind() == "gstring_brace_interpolation"
            && named_children(p)
                .iter()
                .any(|c| c.kind() == "closure_parameters")
        {
            // The closure spans the braces; its block spans its statements.
            let span = self.pos.token(p.start_byte() + 1, p.end_byte());
            let params = named_children(p)
                .into_iter()
                .find(|c| c.kind() == "closure_parameters")
                .map(|c| self.params(c))
                .unwrap_or_default();
            let stmts: Vec<Statement> = named_children(p)
                .into_iter()
                .filter(|c| c.kind() != "closure_parameters")
                .filter_map(|c| self.statement(c))
                .collect();
            let block_span = match (stmts.first(), stmts.last()) {
                (Some(a), Some(z)) => a.span.to(z.span),
                _ => Span::NONE,
            };
            let body = Statement::new(block_span, StatementKind::Block(stmts));
            return Expr::new(
                span,
                ExprKind::Closure {
                    params,
                    body: Box::new(body),
                },
            );
        }
        let Some(v) = field(p, "value").or_else(|| named_children(p).into_iter().next()) else {
            return empty_expr();
        };
        if p.kind() == "gstring_dollar_interpolation" && v.kind() == "identifier" {
            // tree-sitter's identifier includes the `$` and any `.name` parts: `$a.b` is the
            // property `b` of `a`, and each name constant starts at its dot.
            let text = self.text(v);
            let start = v.start_byte() + 1;
            let mut offset = 1;
            let mut expr: Option<Expr> = None;
            for part in text[1..].split('.') {
                let part_start = v.start_byte() + offset;
                let part_end = part_start + part.len();
                expr = Some(match expr {
                    None => Expr::new(
                        self.pos.token(start, part_end),
                        ExprKind::Variable {
                            name: part.to_owned(),
                        },
                    ),
                    Some(object) => {
                        let constant = Expr::new(
                            self.pos.token(part_start - 1, part_end),
                            ExprKind::Constant {
                                value: format!("String:{part}"),
                            },
                        );
                        Expr::new(
                            self.pos.token(start, part_end),
                            ExprKind::Property {
                                object: bx(object),
                                property: bx(constant),
                                name: part.to_owned(),
                            },
                        )
                    }
                });
                offset += part.len() + 1;
            }
            return expr.unwrap_or_else(empty_expr);
        }
        self.expr(v)
    }
}

/// The value of a string's text, with the escapes its quoting allows: slashy strings only `\/`,
/// dollar-slashy strings `$$` and `$/`, other strings Java's escapes.
fn string_value(raw: &str, text: &str) -> String {
    if raw.starts_with("$/") {
        text.replace("$$", "$").replace("$/", "/")
    } else if raw.starts_with('/') {
        text.replace("\\/", "/")
    } else {
        unescape(text)
    }
}

/// The contents of a string literal without its quotes.
fn strip_delimiters(raw: &str) -> &str {
    for (open, close) in [
        ("\"\"\"", "\"\"\""),
        ("'''", "'''"),
        ("$/", "/$"),
        ("\"", "\""),
        ("'", "'"),
        ("/", "/"),
    ] {
        if raw.len() >= open.len() + close.len() && raw.starts_with(open) && raw.ends_with(close) {
            return &raw[open.len()..raw.len() - close.len()];
        }
    }
    raw
}

/// A generated `Throwable` variable (try-with-resources).
fn throwable(name: &str) -> Parameter {
    Parameter {
        alias: None,
        meta: Meta {
            type_name: Some("java.lang.Throwable".into()),
            ..Meta::default()
        },
        span: Span::NONE,
        name: name.into(),
        type_name: "java.lang.Throwable".into(),
        default: None,
    }
}

/// `constX(n, true)`: a generated int constant that keeps the primitive type.
fn int_constant(n: i32) -> Expr {
    Expr::new(
        Span::NONE,
        ExprKind::GeneratedConstant {
            value: format!("Integer:{n}"),
            ty: "int".into(),
        },
    )
}

/// The words after a line-ending dot that Groovy reads as a member and tree-sitter does not
/// (`new`, `class`, `this` and `super` make other shapes in Groovy and stay marked, ADR-023).
const TRAILING_DOT_KEYWORDS: &[&str] = &[
    "as",
    "assert",
    "break",
    "case",
    "catch",
    "const",
    "continue",
    "def",
    "default",
    "do",
    "else",
    "enum",
    "extends",
    "false",
    "finally",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "null",
    "package",
    "return",
    "switch",
    "throw",
    "throws",
    "trait",
    "true",
    "try",
    "var",
    "while",
    "boolean",
    "byte",
    "char",
    "short",
    "int",
    "long",
    "float",
    "double",
    "void",
    "abstract",
    "final",
    "native",
    "private",
    "protected",
    "public",
    "static",
    "strictfp",
    "synchronized",
    "transient",
    "volatile",
];

fn synthetic_method(name: &str, params: Vec<Parameter>, body: Option<Statement>) -> MethodNode {
    let mut m = MethodNode::new(Span::NONE, name, params, body);
    m.synthetic = true;
    m
}

/// A generated parameter with its (resolved) type given.
fn parameter(name: &str, ty: &str) -> Parameter {
    Parameter {
        meta: Meta {
            type_name: Some(ty.into()),
            flags: Some(0),
            ..Meta::default()
        },
        span: Span::NONE,
        name: name.into(),
        type_name: ty.into(),
        default: None,
        alias: None,
    }
}

/// `$INIT(Object[] para) { return this(*para) }`, which `EnumVisitor` adds to every enum class.
fn init_method() -> MethodNode {
    let none = Span::NONE;
    let spread = Expr::new(
        none,
        ExprKind::Spread(bx(Expr::new(
            none,
            ExprKind::Variable {
                name: "para".into(),
            },
        ))),
    );
    let call = Expr::new(
        none,
        ExprKind::ConstructorCall {
            type_name: "java.lang.Object".into(),
            arguments: bx(Expr::new(none, ExprKind::ArgumentList(vec![spread]))),
            special: Some("super"),
            type_span: Span::NONE,
        },
    );
    let body = Statement::new(
        none,
        StatementKind::Block(vec![Statement::new(none, StatementKind::Return(call))]),
    );
    synthetic_method(
        "$INIT",
        vec![parameter("para", "[Ljava.lang.Object;")],
        Some(body),
    )
}

/// An enum constant's own class gets `$INIT` and an empty static initializer.
fn complete_enum_constant_class(c: &mut ClassNode) {
    c.methods.push(init_method());
    add_static_initializer(c, vec![], true);
}

/// Adds statements to the class's static initializer (`<clinit>`, a synthetic method whose
/// block has no position), creating it at the end of the methods if there is none yet.
fn add_static_initializer(c: &mut ClassNode, statements: Vec<Statement>, prepend: bool) {
    let existing = c.methods.iter_mut().find(|m| m.name == "<clinit>");
    match existing.and_then(|m| m.body.as_mut()) {
        Some(Statement {
            kind: StatementKind::Block(list),
            ..
        }) => {
            if prepend {
                let rest = std::mem::take(list);
                list.extend(statements);
                list.extend(rest);
            } else {
                list.extend(statements);
            }
        }
        _ => c.methods.push(synthetic_method(
            "<clinit>",
            vec![],
            Some(Statement::new(Span::NONE, StatementKind::Block(statements))),
        )),
    }
}

/// Path elements: their nodes span only their own element unless outermost (see `chain`).
const PATH_KINDS: &[&str] = &[
    "method_invocation",
    "field_access",
    "safe_navigation_expression",
    "spread_dot_expression",
    "direct_field_access_expression",
    "safe_direct_field_access_expression",
    "spread_direct_field_access_expression",
    "safe_chain_direct_field_access_expression",
    "method_pointer_expression",
    "method_reference_expression",
    "subscript_expression",
    "safe_subscript_expression",
];

/// Path elements that name a property (and, as a call's function, a method).
const PROPERTY_KINDS: &[&str] = &[
    "field_access",
    "safe_navigation_expression",
    "spread_dot_expression",
];

/// The operator tokens that start a member element.
const MEMBER_TOKENS: &[&str] = &[".", "?.", "*.", ".@", "?.@", "*.@", ".&", "::"];

fn empty_expr() -> Expr {
    Expr::new(Span::NONE, ExprKind::Empty)
}

/// Java's escape sequences in a string fragment.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('u') => {
                let hex: String = it.by_ref().take(4).collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// `Class:value` of a number literal, with Groovy's typing rules: integers are `Integer` when
/// they fit, else `Long`, else `BigInteger`; decimals are `BigDecimal`; suffixes pick the type.
fn number_value(text: &str) -> String {
    let t = text.replace('_', "");
    let lower = t.to_ascii_lowercase();
    let is_hex = lower.starts_with("0x");
    let last = lower.chars().last().unwrap_or('0');
    let decimal =
        !is_hex && (lower.contains('.') || lower.contains('e') || matches!(last, 'f' | 'd'));
    if decimal {
        let body = lower.trim_end_matches(['f', 'd', 'g']);
        return match last {
            'f' => format!("Float:{}", java_double(body)),
            'd' => format!("Double:{}", java_double(body)),
            _ => format!("BigDecimal:{}", java_big_decimal(body)),
        };
    }
    let (digits, suffix) = match last {
        'l' | 'g' | 'i' => (&lower[..lower.len() - 1], Some(last)),
        _ => (lower.as_str(), None),
    };
    let (radix, digits) = if let Some(h) = digits.strip_prefix("0x") {
        (16, h)
    } else if let Some(b) = digits.strip_prefix("0b") {
        (2, b)
    } else if digits.len() > 1 && digits.starts_with('0') {
        (8, &digits[1..])
    } else {
        (10, digits)
    };
    let value = i128::from_str_radix(digits, radix).unwrap_or(0);
    match suffix {
        Some('l') => format!("Long:{value}"),
        Some('g') => format!("BigInteger:{value}"),
        _ if i32::try_from(value).is_ok() => format!("Integer:{value}"),
        _ if i64::try_from(value).is_ok() => format!("Long:{value}"),
        _ => format!("BigInteger:{value}"),
    }
}

/// Java's `BigDecimal.toString()` of `new BigDecimal(literal)`: plain notation when the scale is
/// non-negative and the adjusted exponent is at least -6, scientific (`1E+10`) otherwise.
fn java_big_decimal(literal: &str) -> String {
    let (mantissa, exp) = match literal.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().unwrap_or(0)),
        None => (literal, 0),
    };
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits_raw = format!("{int_part}{frac_part}");
    let digits = digits_raw.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let scale = i64::try_from(frac_part.len()).unwrap_or(0) - exp;
    let len = i64::try_from(digits.len()).unwrap_or(0);
    let adjusted = -scale + (len - 1);
    if scale >= 0 && adjusted >= -6 {
        if scale == 0 {
            return digits.to_owned();
        }
        let point = len - scale;
        return if point > 0 {
            let p = usize::try_from(point).unwrap_or(0);
            format!("{}.{}", &digits[..p], &digits[p..])
        } else {
            format!(
                "0.{}{digits}",
                "0".repeat(usize::try_from(-point).unwrap_or(0))
            )
        };
    }
    let (first, rest) = digits.split_at(1);
    let sign = if adjusted >= 0 { "+" } else { "-" };
    let rest = if rest.is_empty() {
        String::new()
    } else {
        format!(".{rest}")
    };
    format!("{first}{rest}E{sign}{}", adjusted.abs())
}

/// Java's `Double.toString` for the simple cases in source literals.
fn java_double(body: &str) -> String {
    match body.parse::<f64>() {
        Ok(v) if v.fract() == 0.0 && v.abs() < 1e7 => format!("{v:.1}"),
        Ok(v) => format!("{v}"),
        Err(_) => body.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_decimal_strings_follow_java() {
        assert_eq!(java_big_decimal("1.5"), "1.5");
        assert_eq!(java_big_decimal("1e10"), "1E+10");
        assert_eq!(java_big_decimal("1.0"), "1.0");
        assert_eq!(java_big_decimal("0.001"), "0.001");
        assert_eq!(java_big_decimal("1e-7"), "1E-7");
        assert_eq!(java_big_decimal("12.5e2"), "1.25E+3");
        assert_eq!(java_big_decimal("12.5e1"), "125");
        assert_eq!(java_big_decimal("1.25e-1"), "0.125");
    }

    #[test]
    fn number_literals_get_groovys_types() {
        assert_eq!(number_value("42"), "Integer:42");
        assert_eq!(number_value("3000000000"), "Long:3000000000");
        assert_eq!(number_value("42L"), "Long:42");
        assert_eq!(number_value("42G"), "BigInteger:42");
        assert_eq!(number_value("0xFF"), "Integer:255");
        assert_eq!(number_value("017"), "Integer:15");
        assert_eq!(number_value("0b1010"), "Integer:10");
        assert_eq!(number_value("1_000"), "Integer:1000");
        assert_eq!(number_value("1.5"), "BigDecimal:1.5");
    }
}
