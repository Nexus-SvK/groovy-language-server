//! Class lookup in the order Groovy's `ResolveVisitor` uses (research/groovy-resolution.md 2.1),
//! over the workspace's source classes and the class path (unit 3).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use groovyls_classpath::{ClassFacts, ClassPath, class_facts_for};
use groovyls_syntax::ast::{ClassKind, ClassNode, Meta, Module};

pub const PRIMITIVES: &[&str] = &[
    "int", "long", "short", "byte", "char", "boolean", "float", "double", "void",
];

/// The default imports, tried in this order for a simple name.
const DEFAULT_PACKAGES: &[&str] = &[
    "java.lang.",
    "java.util.",
    "java.io.",
    "java.net.",
    "groovy.lang.",
    "groovy.util.",
];

pub const ACC_PUBLIC: u32 = 0x0001;
pub const ACC_PRIVATE: u32 = 0x0002;
pub const ACC_PROTECTED: u32 = 0x0004;
pub const ACC_STATIC: u32 = 0x0008;
pub const ACC_FINAL: u32 = 0x0010;
pub const ACC_SYNCHRONIZED: u32 = 0x0020;
pub const ACC_VOLATILE: u32 = 0x0040;
pub const ACC_TRANSIENT: u32 = 0x0080;
pub const ACC_NATIVE: u32 = 0x0100;
pub const ACC_INTERFACE: u32 = 0x0200;
pub const ACC_ABSTRACT: u32 = 0x0400;
pub const ACC_STRICT: u32 = 0x0800;
pub const ACC_ANNOTATION: u32 = 0x2000;
pub const ACC_ENUM: u32 = 0x4000;

/// The modifier bits of the keywords written on a declaration.
pub fn written_modifiers(meta: &Meta) -> u32 {
    meta.modifiers.iter().fold(0, |m, w| {
        m | match w.as_str() {
            "public" => ACC_PUBLIC,
            "private" => ACC_PRIVATE,
            "protected" => ACC_PROTECTED,
            "static" => ACC_STATIC,
            "final" => ACC_FINAL,
            "synchronized" => ACC_SYNCHRONIZED,
            "volatile" => ACC_VOLATILE,
            "transient" => ACC_TRANSIENT,
            "native" => ACC_NATIVE,
            "abstract" => ACC_ABSTRACT,
            "strictfp" => ACC_STRICT,
            _ => 0,
        }
    })
}

/// A resolved (or unresolved) type as a node shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ty {
    /// `getName()`.
    pub name: String,
    /// `isResolved()`: true for class path and JDK classes (and primitives), false for source
    /// classes and for names that did not resolve.
    pub is_resolved: bool,
    /// Whether the lookup found a class at all.
    pub found: bool,
}

impl Ty {
    pub fn object() -> Ty {
        Ty {
            name: "java.lang.Object".into(),
            is_resolved: true,
            found: true,
        }
    }

    pub fn named(name: &str) -> Ty {
        Ty {
            name: name.into(),
            is_resolved: true,
            found: true,
        }
    }

    pub fn unresolved(name: &str) -> Ty {
        Ty {
            name: name.into(),
            is_resolved: false,
            found: false,
        }
    }
}

/// What resolution needs of a source class.
#[derive(Debug, Clone)]
pub struct SourceClass {
    pub name: String,
    pub module: usize,
    pub meta: Meta,
    pub kind: ClassKind,
    pub is_script: bool,
    pub super_written: Option<String>,
    pub interfaces_written: Vec<String>,
    /// Fields (with backing fields of properties): name, written type, position, in order.
    pub fields: Vec<(String, Option<String>, groovyls_syntax::ast::Span)>,
    pub properties: Vec<String>,
    /// Methods as StaticImportVisitor sees them (before CANONICALIZATION adds more).
    pub methods: Vec<SourceMethod>,
    /// Properties: name, static, final, written type.
    pub property_details: Vec<(String, bool, bool, Option<String>)>,
    /// Names of the static fields (backing fields of static properties included).
    pub static_fields: Vec<String>,
}

/// A method of a source class: written parameter types (`None` for `def`) and defaults.
#[derive(Debug, Clone)]
pub struct SourceMethod {
    pub name: String,
    pub is_static: bool,
    /// Declared in an interface, with a body and not static (`isDefault()`).
    pub is_default: bool,
    pub params: Vec<(Option<String>, bool)>,
}

/// A module's imports and package, for lookups from inside it.
#[derive(Debug, Clone, Default)]
pub struct ModuleCtx {
    pub package: String,
    /// (alias, class name)
    pub imports: Vec<(String, String)>,
    /// `import a.b.*` gives `a.b.`
    pub star_imports: Vec<String>,
    /// Classes declared in the file.
    pub classes: Vec<String>,
}

impl ModuleCtx {
    pub fn of(m: &Module) -> ModuleCtx {
        let mut ctx = ModuleCtx {
            package: m.package.clone(),
            ..Default::default()
        };
        for i in &m.imports {
            // "import a.b.C as D"
            let rest = i.text.trim_start_matches("import ");
            if let Some((class, alias)) = rest.split_once(" as ") {
                ctx.imports.push((alias.to_owned(), class.to_owned()));
            }
        }
        for i in &m.star_imports {
            let rest = i.text.trim_start_matches("import ").trim_end_matches('*');
            ctx.star_imports.push(rest.to_owned());
        }
        ctx.classes = m.classes.iter().map(|c| c.name.clone()).collect();
        ctx
    }
}

/// The compilation unit: its source classes, the modules' contexts and the class path.
pub struct Unit<'a> {
    cp: &'a ClassPath,
    pub classes: HashMap<String, SourceClass>,
    pub modules: Vec<ModuleCtx>,
    external: RefCell<HashMap<String, Option<Rc<ClassFacts>>>>,
}

impl<'a> Unit<'a> {
    pub fn new(cp: &'a ClassPath) -> Self {
        Unit {
            cp,
            classes: HashMap::new(),
            modules: Vec::new(),
            external: RefCell::new(HashMap::new()),
        }
    }

    pub fn add_module(&mut self, m: &Module) {
        let index = self.modules.len();
        self.modules.push(ModuleCtx::of(m));
        for c in &m.classes {
            let fields = c
                .fields
                .iter()
                .map(|f| {
                    // A field without a written type (`def x`) is dynamic.
                    let written = f
                        .meta
                        .type_name
                        .clone()
                        .or_else(|| {
                            (f.type_name != "java.lang.Object").then(|| f.type_name.clone())
                        })
                        .filter(|t| t != "def");
                    (f.name.clone(), written, f.span)
                })
                .collect();
            self.classes.insert(
                c.name.clone(),
                SourceClass {
                    name: c.name.clone(),
                    module: index,
                    meta: c.meta.clone(),
                    kind: c.kind,
                    is_script: c.is_script,
                    super_written: c.super_class.as_ref().map(|s| s.name.clone()),
                    interfaces_written: c.interfaces.iter().map(|i| i.name.clone()).collect(),
                    fields,
                    properties: c.properties.iter().map(|p| p.name.clone()).collect(),
                    methods: c
                        .methods
                        .iter()
                        .filter(|m| !m.is_constructor && !m.late)
                        .map(|m| {
                            let flags = m.meta.flags.unwrap_or(0);
                            let is_static = m.meta.has("static") || flags & 0x0008 != 0;
                            let interface = c.meta.keyword.as_deref() == Some("interface");
                            SourceMethod {
                                name: m.name.clone(),
                                is_static,
                                is_default: interface && m.body.is_some() && !is_static,
                                params: m
                                    .params
                                    .iter()
                                    .map(|p| {
                                        let written = p.meta.type_name.clone().or_else(|| {
                                            (!p.type_name.is_empty()
                                                && p.type_name != "java.lang.Object")
                                                .then(|| p.type_name.clone())
                                        });
                                        (written.filter(|t| t != "def"), p.default.is_some())
                                    })
                                    .collect(),
                            }
                        })
                        .collect(),
                    property_details: c
                        .properties
                        .iter()
                        .map(|p| {
                            (
                                p.name.clone(),
                                p.meta.has("static"),
                                p.meta.has("final"),
                                p.meta.type_name.clone(),
                            )
                        })
                        .collect(),
                    static_fields: c
                        .fields
                        .iter()
                        .filter(|f| f.meta.has("static"))
                        .map(|f| f.name.clone())
                        .chain(
                            c.properties
                                .iter()
                                .filter(|p| p.meta.has("static"))
                                .map(|p| p.name.clone()),
                        )
                        .collect(),
                },
            );
        }
    }

    /// The facts of a class path or JDK class (or one of Groovy's own), cached.
    pub fn external(&self, name: &str) -> Option<Rc<ClassFacts>> {
        if let Some(hit) = self.external.borrow().get(name) {
            return hit.clone();
        }
        let facts = class_facts_for(self.cp, name).ok().flatten().map(Rc::new);
        self.external
            .borrow_mut()
            .insert(name.to_owned(), facts.clone());
        facts
    }

    /// A class known by binary name: a source class or an external one.
    pub fn exists(&self, name: &str) -> Option<Ty> {
        if self.classes.contains_key(name) {
            return Some(Ty {
                name: name.to_owned(),
                is_resolved: false,
                found: true,
            });
        }
        self.external(name).map(|f| Ty {
            name: f.name.clone(),
            is_resolved: true,
            found: true,
        })
    }

    /// Resolves a type as written (`String`, `java.util.List`, `Map.Entry`, `int[]`) from inside
    /// `module`, in class `current` (binary name), the way ResolveVisitor does.
    pub fn resolve(&self, written: &str, module: usize, current: Option<&str>) -> Ty {
        let written = written.trim();
        if let Some(element) = written.strip_suffix("[]") {
            let e = self.resolve(element, module, current);
            return Ty {
                name: array_name(&e.name, e.is_resolved),
                ..e
            };
        }
        if written.starts_with('[') {
            // already a JVM array name (`[I`)
            return Ty::named(written);
        }
        if PRIMITIVES.contains(&written) {
            return Ty::named(written);
        }
        let ctx = self.modules.get(module).cloned().unwrap_or_default();
        let simple = !written.contains('.');
        if simple {
            // The current class's own name, then nested classes of it and its outers.
            if let Some(cur) = current {
                if simple_name(cur) == written {
                    return Ty {
                        name: cur.to_owned(),
                        is_resolved: false,
                        found: true,
                    };
                }
                let mut outer = Some(cur.to_owned());
                while let Some(o) = outer {
                    let nested = format!("{o}${written}");
                    if self.classes.contains_key(&nested) {
                        return Ty {
                            name: nested,
                            is_resolved: false,
                            found: true,
                        };
                    }
                    outer = o.rfind('$').map(|i| o[..i].to_owned());
                }
            }
            // Same file, with the package.
            let in_file = format!("{}{written}", ctx.package);
            if ctx.classes.contains(&in_file) {
                return Ty {
                    name: in_file,
                    is_resolved: false,
                    found: true,
                };
            }
        }
        // Aliases and explicit imports; `Imp.Inner` as `Imp$Inner`.
        let first = written.split('.').next().unwrap_or(written);
        for (alias, class) in &ctx.imports {
            if alias == first {
                let target = if simple {
                    class.clone()
                } else {
                    format!("{class}${}", written[first.len() + 1..].replace('.', "$"))
                };
                if let Some(t) = self.exists(&target) {
                    return t;
                }
                // An import that does not resolve still names the type (the error is reported
                // on the import).
                if simple {
                    return Ty {
                        name: target,
                        is_resolved: false,
                        found: true,
                    };
                }
            }
        }
        if simple {
            // Same package.
            if let Some(t) = self.exists(&format!("{}{written}", ctx.package)) {
                return t;
            }
            // Star imports, in order.
            for pkg in &ctx.star_imports {
                if let Some(t) = self.exists(&format!("{pkg}{written}")) {
                    return t;
                }
            }
        }
        // Any class of the compile unit with this name.
        if self.classes.contains_key(written) {
            return Ty {
                name: written.to_owned(),
                is_resolved: false,
                found: true,
            };
        }
        let lower = written.chars().next().is_some_and(char::is_lowercase);
        if simple && !lower {
            for pkg in DEFAULT_PACKAGES {
                if let Some(t) = self.exists(&format!("{pkg}{written}")) {
                    return t;
                }
            }
            for special in ["java.math.BigInteger", "java.math.BigDecimal"] {
                if simple_name(special) == written
                    && let Some(t) = self.exists(special)
                {
                    return t;
                }
            }
        }
        // The class path: a simple name only from a file without a package.
        if (ctx.package.is_empty() || !simple) && !(simple && lower) {
            if let Some(t) = self.exists(written) {
                return t;
            }
            // `a.B.C` as `a.B$C`, `a$B$C`, ...
            let mut name = written.to_owned();
            while let Some(i) = name.rfind('.') {
                name.replace_range(i..=i, "$");
                if let Some(t) = self.exists(&name) {
                    return t;
                }
            }
        }
        Ty::unresolved(written)
    }

    /// The binary name of a class's superclass as Groovy sets it after resolution.
    pub fn super_of(&self, c: &SourceClass) -> Ty {
        match (&c.super_written, c.meta.keyword.as_deref()) {
            (Some(s), _) => self.resolve(s, c.module, Some(&c.name)),
            _ if c.is_script => Ty::named("groovy.lang.Script"),
            (None, Some("enum")) => Ty::named("java.lang.Enum"),
            _ => Ty::object(),
        }
    }
}

pub fn simple_name(binary: &str) -> &str {
    let after_dot = binary.rsplit('.').next().unwrap_or(binary);
    after_dot.rsplit('$').next().unwrap_or(after_dot)
}

/// `ClassNode.makeArray().getName()`: class-backed components (primitives, JDK and class path
/// classes) give the JVM name, source classes `Name[]`.
pub fn array_name(component: &str, class_backed: bool) -> String {
    let code = match component {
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
        Some(c) => format!("[{c}"),
        None if component.starts_with('[') => format!("[{component}"),
        None if class_backed => format!("[L{component};"),
        None => format!("{component}[]"),
    }
}

/// `ClassHelper.getWrapper()` for a primitive type name.
pub fn wrapper(name: &str) -> &str {
    match name {
        "int" => "java.lang.Integer",
        "long" => "java.lang.Long",
        "short" => "java.lang.Short",
        "byte" => "java.lang.Byte",
        "char" => "java.lang.Character",
        "boolean" => "java.lang.Boolean",
        "float" => "java.lang.Float",
        "double" => "java.lang.Double",
        "void" => "java.lang.Void",
        other => other,
    }
}

/// Finds a source class by name among a module's classes.
pub fn find_class<'m>(m: &'m Module, name: &str) -> Option<&'m ClassNode> {
    m.classes.iter().find(|c| c.name == name)
}
