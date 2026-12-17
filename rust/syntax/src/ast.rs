//! The Groovy AST the language server works on: the node kinds and positions the Groovy 4.0.26
//! compiler produces by the end of its CONVERSION phase, as far as the Java server's
//! `ASTNodeVisitor` indexes them (research/groovy-parser.md section 0).
//!
//! Positions are Groovy's: 1-based lines, 1-based columns counted in characters (a tab counts
//! one), and an exclusive last column. `-1` means the compiler gives the node no position.

/// A node's position, as Groovy reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: i32,
    pub column: i32,
    pub last_line: i32,
    pub last_column: i32,
}

/// No position (`-1` everywhere), as Groovy has for generated nodes.
impl Default for Span {
    fn default() -> Self {
        Span::NONE
    }
}

impl Span {
    /// No position (generated code).
    pub const NONE: Span = Span {
        line: -1,
        column: -1,
        last_line: -1,
        last_column: -1,
    };

    pub fn new(line: i32, column: i32, last_line: i32, last_column: i32) -> Self {
        Span {
            line,
            column,
            last_line,
            last_column,
        }
    }

    /// From the start of `self` to the end of `end`.
    pub fn to(self, end: Span) -> Span {
        Span {
            last_line: end.last_line,
            last_column: end.last_column,
            ..self
        }
    }

    /// Only the start of `self`; the end is unknown (Groovy's implicit `this`).
    pub fn start_only(self) -> Span {
        Span {
            last_line: -1,
            last_column: -1,
            ..self
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Module {
    /// The package with a trailing dot (`com.example.`), or empty.
    pub package: String,
    /// Classes in the order `ModuleNode.getClasses()` returns them: the script class first when
    /// there is one, then declared classes, inner classes after their outer class.
    pub classes: Vec<ClassNode>,
    pub imports: Vec<Import>,
    pub star_imports: Vec<Import>,
    pub static_imports: Vec<Import>,
    pub static_star_imports: Vec<Import>,
    /// A member access whose dot ends a line (`b.` then `def c` on the next line). Groovy
    /// continues it on the next line, into a command call when the member is a keyword
    /// (`b.def(c = ...)`); tree-sitter reads a declaration or two statements, so this module's
    /// shape may differ from Groovy's.
    pub trailing_dot: bool,
    /// The package declaration's position (`ModuleNode.getPackage()`), none without one.
    pub package_span: Span,
}

/// An `import`; `text` is `ImportNode.getText()`.
#[derive(Debug, Clone)]
pub struct Import {
    pub span: Span,
    pub text: String,
}

/// Which Java class Groovy uses for the class node; the dump shows its simple name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassKind {
    Class,
    Inner,
    EnumConstant,
}

#[derive(Debug, Clone)]
pub struct ClassNode {
    pub span: Span,
    pub kind: ClassKind,
    /// Fully qualified name as Groovy builds it at CONVERSION (`pkg.Name`, `Outer$Inner`).
    pub name: String,
    pub is_script: bool,
    /// The superclass as written, when written (indexed only when it has a position).
    pub super_class: Option<TypeRef>,
    pub interfaces: Vec<TypeRef>,
    pub properties: Vec<PropertyNode>,
    pub fields: Vec<FieldNode>,
    pub constructors: Vec<MethodNode>,
    pub methods: Vec<MethodNode>,
    pub object_initializers: Vec<Statement>,
    /// Member values of the class's annotations, in order (visited before the imports). A
    /// record's compact constructor arrives here as a closure, as Groovy stores it.
    pub annotation_values: Vec<Expr>,
    pub meta: Meta,
}

impl ClassNode {
    pub fn new(span: Span, kind: ClassKind, name: String) -> Self {
        ClassNode {
            span,
            kind,
            name,
            is_script: false,
            super_class: None,
            interfaces: vec![],
            properties: vec![],
            fields: vec![],
            constructors: vec![],
            methods: vec![],
            object_initializers: vec![],
            annotation_values: vec![],
            meta: Meta::default(),
        }
    }
}

/// A type as written in source.
#[derive(Debug, Clone)]
pub struct TypeRef {
    pub span: Span,
    pub name: String,
}

/// What a declaration says about itself, as written: what resolution and the providers need
/// beyond the node's shape.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    /// Modifier keywords as written (`public`, `static`, `final`, `def`, ...), in order.
    pub modifiers: Vec<String>,
    /// The `/** ... */` comment right before the declaration, as written.
    pub doc: Option<String>,
    /// The declared type as written, without generics (`None` for `def` or no type).
    pub type_name: Option<String>,
    /// The declaration kind keyword of a class: `class`, `interface`, `enum`, `trait`,
    /// `record`, `@interface`.
    pub keyword: Option<String>,
    /// Type parameters of a class or method: name and first bound as written (`T extends A`).
    pub type_params: Vec<(String, Option<String>)>,
    /// Modifier bits of a generated declaration (not derived from written keywords).
    pub flags: Option<u32>,
    /// Per-variable types of a multi-assignment declaration (`def (int x, String y)`).
    pub types: Vec<Option<String>>,
    /// Names of the annotations on the declaration, as written.
    pub annotations: Vec<String>,
}

impl Meta {
    pub fn has(&self, word: &str) -> bool {
        self.modifiers.iter().any(|m| m == word)
    }
}

#[derive(Debug, Clone)]
pub struct FieldNode {
    pub meta: Meta,
    pub span: Span,
    pub name: String,
    pub type_name: String,
    pub initial: Option<Expr>,
    /// Backing fields of properties are synthetic: not indexed, but they still visit their
    /// initial value.
    pub synthetic: bool,
}

#[derive(Debug, Clone)]
pub struct PropertyNode {
    pub meta: Meta,
    pub span: Span,
    pub name: String,
    pub initial: Option<Expr>,
}

#[derive(Debug, Clone)]
pub struct MethodNode {
    pub span: Span,
    /// `<init>` for constructors.
    pub name: String,
    pub is_constructor: bool,
    pub params: Vec<Parameter>,
    pub return_type: String,
    pub body: Option<Statement>,
    /// Generated methods (`<clinit>`, enum helpers) are synthetic: not indexed themselves, but
    /// their code and parameters are.
    pub synthetic: bool,
    /// Generated in CANONICALIZATION, after the resolution rewrites: its code is left as built.
    pub late: bool,
    pub annotation_values: Vec<Expr>,
    pub meta: Meta,
}

impl MethodNode {
    pub fn new(span: Span, name: &str, params: Vec<Parameter>, body: Option<Statement>) -> Self {
        MethodNode {
            span,
            name: name.to_owned(),
            is_constructor: name == "<init>",
            params,
            return_type: "java.lang.Object".into(),
            body,
            synthetic: false,
            late: false,
            annotation_values: vec![],
            meta: Meta::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub meta: Meta,
    pub span: Span,
    pub name: String,
    pub type_name: String,
    pub default: Option<Expr>,
    /// Copies of one Groovy `Parameter` (an enum constructor's parameters reused by its constant
    /// classes) share this token, and with it one identity in the index.
    pub alias: Option<std::rc::Rc<()>>,
}

#[derive(Debug, Clone)]
pub struct Statement {
    pub span: Span,
    pub kind: StatementKind,
}

#[derive(Debug, Clone)]
pub enum StatementKind {
    Block(Vec<Statement>),
    Expression(Expr),
    Return(Expr),
    /// `boolean` is a `BooleanExpression`.
    If {
        boolean: Expr,
        then: Box<Statement>,
        otherwise: Box<Statement>,
    },
    /// `collection` is the iterated expression, or a `ClosureListExpression` for a classic loop.
    For {
        collection: Expr,
        body: Box<Statement>,
        /// The loop variable of a for-in loop (not indexed); none for a classic loop.
        variable: Option<Box<Parameter>>,
    },
    While {
        boolean: Expr,
        body: Box<Statement>,
    },
    DoWhile {
        body: Box<Statement>,
        boolean: Expr,
    },
    Assert {
        boolean: Expr,
        message: Expr,
    },
    Throw(Expr),
    Break,
    Continue,
    Synchronized {
        expr: Expr,
        body: Box<Statement>,
    },
    TryCatch {
        body: Box<Statement>,
        catches: Vec<Statement>,
        finally: Box<Statement>,
    },
    /// A multi-catch makes one catch per type, each with its own copy of the block.
    Catch {
        body: Box<Statement>,
        /// The caught variable, with this copy's type (not indexed).
        param: Box<Parameter>,
    },
    Switch {
        expr: Expr,
        cases: Vec<Statement>,
        default: Box<Statement>,
    },
    Case {
        expr: Expr,
        body: Box<Statement>,
    },
    Empty,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub span: Span,
    pub kind: ExprKind,
}

/// Expressions. Each variant's children are listed in the order Groovy's `CodeVisitorSupport`
/// visits them; see [`Expr::children`].
#[derive(Debug, Clone)]
pub enum ExprKind {
    /// `value` as `Class:value`, the way the oracle prints `ConstantExpression.getValue()`.
    Constant {
        value: String,
    },
    Variable {
        name: String,
    },
    Class {
        type_name: String,
    },
    MethodCall {
        object: Box<Expr>,
        method: Box<Expr>,
        arguments: Box<Expr>,
        name: String,
    },
    StaticMethodCall {
        arguments: Box<Expr>,
        method: String,
    },
    ConstructorCall {
        type_name: String,
        arguments: Box<Expr>,
        /// `this(...)` or `super(...)` in a constructor: Groovy's own `ClassNode.THIS` /
        /// `ClassNode.SUPER`, named java.lang.Object.
        special: Option<&'static str>,
        /// The position of `getType()` (the created name, or an anonymous class's body).
        type_span: Span,
    },
    /// `op` is the operator token text; `[` for subscripts.
    Binary {
        op: String,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Declaration {
        op: String,
        left: Box<Expr>,
        right: Box<Expr>,
        /// The declared type and modifiers (`int x = 1`, `final def y`).
        meta: Box<Meta>,
    },
    Property {
        object: Box<Expr>,
        property: Box<Expr>,
        name: String,
    },
    Attribute {
        object: Box<Expr>,
        property: Box<Expr>,
        name: String,
    },
    Ternary {
        boolean: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    /// `value ?: otherwise`. Groovy's boolean is `BooleanExpression(value)` and its true
    /// expression is `value` itself, so the index visits that one node twice.
    Elvis {
        value: Box<Expr>,
        otherwise: Box<Expr>,
    },
    Boolean(Box<Expr>),
    Not(Box<Expr>),
    Postfix(Box<Expr>),
    Prefix(Box<Expr>),
    UnaryMinus(Box<Expr>),
    UnaryPlus(Box<Expr>),
    BitwiseNegation(Box<Expr>),
    Cast {
        type_name: String,
        expr: Box<Expr>,
    },
    ArgumentList(Vec<Expr>),
    Tuple(Vec<Expr>),
    /// Named arguments of a call: `f(a: 1)`.
    NamedArgumentList(Vec<Expr>),
    List(Vec<Expr>),
    Array {
        values: Vec<Expr>,
        sizes: Vec<Expr>,
        /// Element type as written (`int` in `new int[3][4]`) and the number of dimensions.
        element: String,
        dims: usize,
    },
    Map(Vec<Expr>),
    MapEntry {
        key: Box<Expr>,
        value: Box<Expr>,
    },
    Range {
        from: Box<Expr>,
        to: Box<Expr>,
    },
    Spread(Box<Expr>),
    SpreadMap(Box<Expr>),
    MethodPointer {
        expr: Box<Expr>,
        method: Box<Expr>,
    },
    MethodReference {
        expr: Box<Expr>,
        method: Box<Expr>,
    },
    /// Strings first, then values, as `GStringExpression` visits them.
    GString {
        strings: Vec<Expr>,
        values: Vec<Expr>,
    },
    Closure {
        params: Vec<Parameter>,
        body: Box<Statement>,
    },
    Lambda {
        params: Vec<Parameter>,
        body: Box<Statement>,
    },
    ClosureList(Vec<Expr>),
    /// A field access Groovy generates; `ty` is the field's type (`FieldExpression.getType()`).
    Field {
        name: String,
        ty: String,
    },
    /// A variable reference Groovy creates after scope analysis, with its type and target given
    /// (`accessed` in the oracle's form, e.g. `Parameter args`); a `VariableExpression`.
    GeneratedVariable {
        name: String,
        ty: String,
        origin: String,
        dynamic: bool,
        accessed: Option<String>,
    },
    /// A constant Groovy generates with an explicit type (`constX(1, true)` keeps `int`).
    GeneratedConstant {
        value: String,
        ty: String,
    },
    /// `ArgumentListExpression.EMPTY_ARGUMENTS`, one shared node.
    EmptyArguments,
    /// `ConstantExpression.NULL`, one shared node.
    NullConstant,
    /// `VariableExpression.THIS_EXPRESSION`, one node shared by all generated code that uses it.
    This,
    /// One node Groovy uses in several places (generated code reuses a variable node); the index
    /// visits the shared node each time.
    Shared(std::rc::Rc<Expr>),
    /// `MethodCallExpression.NO_ARGUMENTS`, an anonymous `TupleExpression` subclass: its simple
    /// name is empty.
    NoArguments,
    /// Not indexed (`EmptyExpression`), e.g. the right side of `int x`.
    Empty,
}

impl Expr {
    pub fn new(span: Span, kind: ExprKind) -> Self {
        Expr { span, kind }
    }

    /// The simple name of the Groovy class for this node, as the oracle prints it.
    pub fn groovy_class(&self) -> &'static str {
        use ExprKind::*;
        match &self.kind {
            Constant { .. } => "ConstantExpression",
            Variable { .. } => "VariableExpression",
            Class { .. } => "ClassExpression",
            MethodCall { .. } => "MethodCallExpression",
            StaticMethodCall { .. } => "StaticMethodCallExpression",
            ConstructorCall { .. } => "ConstructorCallExpression",
            Binary { .. } => "BinaryExpression",
            Declaration { .. } => "DeclarationExpression",
            Property { .. } => "PropertyExpression",
            Attribute { .. } => "AttributeExpression",
            Ternary { .. } => "TernaryExpression",
            Elvis { .. } => "ElvisOperatorExpression",
            Boolean(_) => "BooleanExpression",
            Not(_) => "NotExpression",
            Postfix(_) => "PostfixExpression",
            Prefix(_) => "PrefixExpression",
            UnaryMinus(_) => "UnaryMinusExpression",
            UnaryPlus(_) => "UnaryPlusExpression",
            BitwiseNegation(_) => "BitwiseNegationExpression",
            Cast { .. } => "CastExpression",
            ArgumentList(_) => "ArgumentListExpression",
            Tuple(_) => "TupleExpression",
            NamedArgumentList(_) => "NamedArgumentListExpression",
            List(_) => "ListExpression",
            Array { .. } => "ArrayExpression",
            Map(_) => "MapExpression",
            MapEntry { .. } => "MapEntryExpression",
            Range { .. } => "RangeExpression",
            Spread(_) => "SpreadExpression",
            SpreadMap(_) => "SpreadMapExpression",
            MethodPointer { .. } => "MethodPointerExpression",
            MethodReference { .. } => "MethodReferenceExpression",
            GString { .. } => "GStringExpression",
            Closure { .. } => "ClosureExpression",
            Lambda { .. } => "LambdaExpression",
            ClosureList(_) => "ClosureListExpression",
            Field { .. } => "FieldExpression",
            Shared(inner) => inner.groovy_class(),
            GeneratedVariable { .. } | This => "VariableExpression",
            GeneratedConstant { .. } => "ConstantExpression",
            EmptyArguments => "ArgumentListExpression",
            NullConstant => "ConstantExpression",
            NoArguments => "",
            Empty => "EmptyExpression",
        }
    }
}

impl Statement {
    pub fn new(span: Span, kind: StatementKind) -> Self {
        Statement { span, kind }
    }

    pub fn empty() -> Self {
        Statement {
            span: Span::NONE,
            kind: StatementKind::Empty,
        }
    }

    pub fn groovy_class(&self) -> &'static str {
        use StatementKind::*;
        match &self.kind {
            Block(_) => "BlockStatement",
            Expression(_) => "ExpressionStatement",
            Return(_) => "ReturnStatement",
            If { .. } => "IfStatement",
            For { .. } => "ForStatement",
            While { .. } => "WhileStatement",
            DoWhile { .. } => "DoWhileStatement",
            Assert { .. } => "AssertStatement",
            Throw(_) => "ThrowStatement",
            Break => "BreakStatement",
            Continue => "ContinueStatement",
            Synchronized { .. } => "SynchronizedStatement",
            TryCatch { .. } => "TryCatchStatement",
            Catch { .. } => "CatchStatement",
            Switch { .. } => "SwitchStatement",
            Case { .. } => "CaseStatement",
            // `EmptyStatement.INSTANCE` is an anonymous subclass: its simple name is empty.
            Empty => "",
        }
    }
}
