//! What the providers read from a class-file ClassNode, computed the way Groovy 4.0.26 builds it
//! (research/class-files.md 1.3, checked against `oracle/`).
//!
//! Two kinds of node exist. A decompiled node (`DecompiledClassNode`, via ASM) keeps the class
//! file's member order, ASM's access flags (raw flags plus ACC_SYNTHETIC / ACC_DEPRECATED /
//! ACC_RECORD from attributes), and names parameters from MethodParameters, else `param0`...
//! A reflected node (`ClassHelper.make(Class)` on the server's JVM) has reflection's flags and
//! `arg0`... names; its member order is HotSpot's and cannot be derived from the class file
//! (DIFFERENCES.md), so this crate gives class-file order.

use crate::classfile::{
    ACC_ABSTRACT, ACC_ENUM, ACC_INTERFACE, ACC_RECORD, ACC_SUPER, ClassFile, Field, Method,
};
use crate::signature::{
    TypeSig, parse_class_signature, parse_field_signature, parse_method_signature,
};

/// A type as the providers see it: `getName()`, `getNameWithoutPackage()`,
/// `isGenericsPlaceHolder()`, `getComponentType()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeFacts {
    pub name: String,
    pub name_without_package: String,
    pub placeholder: bool,
    pub component: Option<Box<TypeFacts>>,
    /// Backed by a `java.lang.Class` in Groovy (primitives, core types, reflected classes,
    /// type variables): an array of it gets the JVM name (`[Ljava.lang.String;`), otherwise
    /// `Name[]`.
    class_backed: bool,
}

impl TypeFacts {
    pub(crate) fn new(name: String, class_backed: bool) -> TypeFacts {
        TypeFacts {
            name_without_package: name_without_package(&name),
            name,
            placeholder: false,
            component: None,
            class_backed,
        }
    }

    fn rename(&mut self, name: &str) {
        self.name = name.to_string();
        self.name_without_package = name_without_package(name);
    }

    pub fn is_array(&self) -> bool {
        self.component.is_some()
    }
}

/// `ClassNode.getNameWithoutPackage()`: after the last `.` (if not at 0).
pub fn name_without_package(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_string(),
        _ => name.to_string(),
    }
}

/// `ClassNode.getPackageName()`.
pub fn package_name(name: &str) -> Option<String> {
    match name.rfind('.') {
        Some(i) if i > 0 => Some(name[..i].to_string()),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Decompiled,
    Reflected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldFacts {
    pub name: String,
    pub modifiers: u32,
    pub ty: TypeFacts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamFacts {
    pub name: String,
    pub ty: TypeFacts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodFacts {
    pub name: String,
    pub modifiers: u32,
    /// `None` for constructors.
    pub return_type: Option<TypeFacts>,
    pub parameters: Vec<ParamFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassFacts {
    pub kind: NodeKind,
    pub name: String,
    pub name_without_package: String,
    pub package_name: Option<String>,
    pub modifiers: u32,
    pub super_class: Option<TypeFacts>,
    pub interfaces: Vec<TypeFacts>,
    pub fields: Vec<FieldFacts>,
    /// Methods without constructors and `<clinit>`.
    pub methods: Vec<MethodFacts>,
    pub constructors: Vec<MethodFacts>,
}

impl ClassFacts {
    pub fn is_interface(&self) -> bool {
        self.modifiers & ACC_INTERFACE != 0
    }
    pub fn is_enum(&self) -> bool {
        self.modifiers & ACC_ENUM != 0
    }
    pub fn is_abstract(&self) -> bool {
        self.modifiers & ACC_ABSTRACT != 0
    }
}

/// Tells whether a referenced class would be a Class-backed node in Groovy: the core types and
/// classes of application-loader JDK modules (both come from `ClassHelper.make(Class)`).
pub trait Backing {
    fn is_class_backed(&self, binary_name: &str) -> bool;
}

impl<F: Fn(&str) -> bool> Backing for F {
    fn is_class_backed(&self, binary_name: &str) -> bool {
        self(binary_name)
    }
}

struct Ctx<'a> {
    kind: NodeKind,
    backing: &'a dyn Backing,
}

fn jvm_array_name(component: &str) -> String {
    let code = match component {
        "byte" => Some('B'),
        "char" => Some('C'),
        "double" => Some('D'),
        "float" => Some('F'),
        "int" => Some('I'),
        "long" => Some('J'),
        "short" => Some('S'),
        "boolean" => Some('Z'),
        _ => None,
    };
    match code {
        Some(c) => format!("[{c}"),
        None if component.starts_with('[') => format!("[{component}"),
        None => format!("[L{component};"),
    }
}

/// `ClassNode.makeArray()`.
fn make_array(component: TypeFacts) -> TypeFacts {
    let name = if component.class_backed {
        jvm_array_name(&component.name)
    } else {
        format!("{}[]", component.name)
    };
    let mut t = TypeFacts::new(name, component.class_backed);
    t.component = Some(Box::new(component));
    t
}

impl Ctx<'_> {
    fn class_type(&self, name: String) -> TypeFacts {
        let backed = self.kind == NodeKind::Reflected || self.backing.is_class_backed(&name);
        TypeFacts::new(name, backed)
    }

    /// A type from a signature or descriptor. Type variables become placeholders redirected to
    /// `java.lang.Object` (`Java8.configureTypeVariableReference`).
    fn ty(&self, t: &TypeSig) -> TypeFacts {
        match t {
            TypeSig::Base(b) => TypeFacts::new(b.keyword().to_string(), true),
            TypeSig::Class(c) => self.class_type(c.binary_name()),
            TypeSig::TypeVar(_) => {
                let mut f = TypeFacts::new("java.lang.Object".to_string(), true);
                f.placeholder = true;
                f
            }
            TypeSig::Array(inner) => make_array(self.ty(inner)),
        }
    }

    fn ret(&self, t: Option<&TypeSig>) -> TypeFacts {
        match t {
            Some(t) => self.ty(t),
            None => TypeFacts::new("void".to_string(), true),
        }
    }

    /// Combines the generic type with the erasure from the descriptor.
    fn erase(&self, mut generic: TypeFacts, erasure: TypeFacts) -> TypeFacts {
        match self.kind {
            // TypeSignatureParser.applyErasure: one array level with a placeholder component,
            // or a placeholder, takes the erasure's name.
            NodeKind::Decompiled => {
                if generic.is_array() && erasure.is_array() {
                    if let (Some(gc), Some(ec)) =
                        (generic.component.as_mut(), erasure.component.as_ref())
                        && gc.placeholder
                    {
                        gc.rename(&ec.name);
                        generic.rename(&erasure.name);
                    }
                } else if generic.placeholder {
                    generic.rename(&erasure.name);
                }
                generic
            }
            // Java8.makeClassNode: a generic type redirects to the raw class, so the name is
            // always the erasure's; a generic array keeps its own component.
            NodeKind::Reflected => {
                generic.rename(&erasure.name);
                if !generic.is_array() {
                    generic.component = erasure.component;
                }
                generic
            }
        }
    }
}

fn field_facts(ctx: &Ctx<'_>, f: &Field) -> FieldFacts {
    let erasure = ctx.ty(&f.descriptor);
    let ty = match f.signature.as_deref().map(parse_field_signature) {
        Some(Ok(sig)) => ctx.erase(ctx.ty(&sig), erasure),
        _ => erasure,
    };
    let modifiers = match ctx.kind {
        NodeKind::Decompiled => f.markers.asm_flags(f.access_flags),
        NodeKind::Reflected => u32::from(f.access_flags),
    };
    FieldFacts {
        name: f.name.clone(),
        modifiers,
        ty,
    }
}

fn method_facts(ctx: &Ctx<'_>, m: &Method) -> MethodFacts {
    let mut params: Vec<TypeFacts> = m.params.iter().map(|p| ctx.ty(p)).collect();
    let mut ret = ctx.ret(m.ret.as_ref());
    if let Some(Ok(sig)) = m.signature.as_deref().map(parse_method_signature) {
        match ctx.kind {
            // MemberSignatureParser: signature parameters overwrite descriptor parameters from
            // index 0, even when the counts differ (enum and inner-class constructors).
            NodeKind::Decompiled => {
                for (i, p) in sig.params.iter().enumerate() {
                    if let Some(slot) = params.get_mut(i) {
                        let erasure = slot.clone();
                        *slot = ctx.erase(ctx.ty(p), erasure);
                    }
                }
            }
            // Java8.makeParameters: one parameter per generic parameter type, each redirected
            // to the raw type at the same index (so an enum constructor `(String, int, Class)`
            // with signature `(Class<..>)` shows one parameter of type String).
            NodeKind::Reflected => {
                params = sig
                    .params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| match params.get(i) {
                        Some(raw) => ctx.erase(ctx.ty(p), raw.clone()),
                        None => ctx.ty(p),
                    })
                    .collect();
            }
        }
        ret = ctx.erase(ctx.ret(sig.ret.as_ref()), ret);
    }
    let prefix = match ctx.kind {
        NodeKind::Decompiled => "param",
        NodeKind::Reflected => "arg",
    };
    let parameters = params
        .into_iter()
        .enumerate()
        .map(|(i, ty)| {
            let given = m
                .parameter_names
                .as_ref()
                .and_then(|n| n.get(i))
                .and_then(|n| n.clone());
            ParamFacts {
                name: given.unwrap_or_else(|| format!("{prefix}{i}")),
                ty,
            }
        })
        .collect();
    let modifiers = match ctx.kind {
        NodeKind::Decompiled => m.markers.asm_flags(m.access_flags),
        NodeKind::Reflected => u32::from(m.access_flags),
    };
    let is_ctor = m.name == "<init>";
    MethodFacts {
        name: m.name.clone(),
        modifiers,
        return_type: if is_ctor { None } else { Some(ret) },
        parameters,
    }
}

/// Fields `jdk.internal.reflect.Reflection.fieldFilterMap` hides from `getDeclaredFields()`
/// (JDK 21), for the classes that can be reflection-backed nodes.
fn reflection_hides_field(class: &str, field: &str) -> bool {
    match class {
        "java.lang.Class" => matches!(field, "classLoader" | "classData"),
        "java.lang.System" => field == "security",
        "java.lang.ClassLoader"
        | "java.lang.Module"
        | "java.lang.reflect.AccessibleObject"
        | "java.lang.reflect.Constructor"
        | "java.lang.reflect.Field"
        | "java.lang.reflect.Method"
        | "jdk.internal.reflect.Reflection" => true,
        _ => false,
    }
}

/// Builds the facts of a class as Groovy shows them for a node of the given kind.
pub fn class_facts(class: &ClassFile, kind: NodeKind, backing: &dyn Backing) -> ClassFacts {
    let ctx = Ctx { kind, backing };
    let modifiers = match kind {
        NodeKind::Decompiled => match class.inner_access_flags {
            Some(f) => u32::from(f),
            None => {
                let mut f = class.markers.asm_flags(class.access_flags);
                if class.is_record {
                    f |= ACC_RECORD;
                }
                f
            }
        },
        // Class.getModifiers(): InnerClasses flags or access flags, without ACC_SUPER.
        NodeKind::Reflected => {
            u32::from(class.inner_access_flags.unwrap_or(class.access_flags)) & 0x7FFF & !ACC_SUPER
        }
    };
    let is_interface = modifiers & ACC_INTERFACE != 0;
    let sig = class
        .signature
        .as_deref()
        .and_then(|s| parse_class_signature(s).ok());
    let (super_name, interface_names): (Option<String>, Vec<String>) = match &sig {
        Some(s) => (
            class
                .super_name
                .as_ref()
                .map(|_| s.superclass.binary_name()),
            s.interfaces.iter().map(|i| i.binary_name()).collect(),
        ),
        None => (class.super_name.clone(), class.interfaces.clone()),
    };
    // Reflection gives interfaces no superclass; ASM gives them java.lang.Object.
    let super_class = match kind {
        NodeKind::Reflected if is_interface => None,
        _ => super_name.map(|n| ctx.class_type(n)),
    };
    let interfaces = interface_names
        .into_iter()
        .map(|n| ctx.class_type(n))
        .collect();
    let fields = class
        .fields
        .iter()
        .filter(|f| kind == NodeKind::Decompiled || !reflection_hides_field(&class.name, &f.name))
        .map(|f| field_facts(&ctx, f))
        .collect();
    let mut methods = Vec::new();
    let mut constructors = Vec::new();
    for m in &class.methods {
        match m.name.as_str() {
            "<clinit>" => {}
            "<init>" => constructors.push(method_facts(&ctx, m)),
            _ => methods.push(method_facts(&ctx, m)),
        }
    }
    ClassFacts {
        kind,
        name: class.name.clone(),
        name_without_package: name_without_package(&class.name),
        package_name: package_name(&class.name),
        modifiers,
        super_class,
        interfaces,
        fields,
        methods,
        constructors,
    }
}
