//! StaticImportVisitor's rewrite of an implicit-`this` call (Groovy 4.0.26,
//! `StaticImportVisitor.transformMethodCallExpression`): a call `name(args)` becomes a
//! `StaticMethodCallExpression` when it reaches a statically imported method, or a static method
//! of the current class (or its superclasses) that no instance method could take.
//!
//! Ported: the instance and static method checks (`tryFindPossibleMethod`, `hasPossibleMethod`,
//! `ClassNodeUtils.hasPossibleStaticMethod` with property accessors Groovy will generate,
//! `hasPossibleStaticProperty`), outer classes, closures, static methods, static imports and
//! static star imports of methods. The forms that rewrite into other shapes (a static field or
//! property called as a closure, accessor imports), a call inside `this(...)`/`super(...)`
//! (which the AST does not tell from `new Object(...)`) where that would decide, and calls in
//! traits are reported as `Unmodelled`: navigation leaves those files to Java.

use std::rc::Rc;

use groovyls_classpath::ClassFacts;
use groovyls_syntax::ast::Module;

use crate::types::{SourceClass, Unit};

const OBJECT: &str = "java.lang.Object";
const ACC_PUBLIC: u32 = 0x0001;
const ACC_STATIC: u32 = 0x0008;
const ACC_INTERFACE: u32 = 0x0200;
const ACC_ABSTRACT: u32 = 0x0400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Keep,
    Static,
    Unmodelled,
}

/// An implicit-`this` call and where it is.
pub struct Call<'c> {
    pub class: &'c str,
    pub name: &'c str,
    /// The arguments' types; spread arguments are marked.
    pub args: Vec<(String, bool)>,
    /// The method is a constant string (not a GString).
    pub constant_name: bool,
    /// Inside a static method.
    pub static_method: bool,
    /// Inside the arguments of a `new Object(...)`, which may be `this(...)` or `super(...)`.
    pub maybe_special: bool,
    pub in_closure: bool,
}

/// The module's static imports: `(alias, class, member)` in map order, and star imports.
pub struct Imports {
    pub single: Vec<(String, String, String)>,
    pub star: Vec<String>,
}

impl Imports {
    pub fn of(m: &Module) -> Imports {
        let mut single: Vec<(String, String, String)> = Vec::new();
        for i in &m.static_imports {
            let rest = i.text.trim_start_matches("import static ");
            let (path, alias) = match rest.split_once(" as ") {
                Some((p, a)) => (p, Some(a)),
                None => (rest, None),
            };
            let Some((class, member)) = path.rsplit_once('.') else {
                continue;
            };
            let alias = alias.unwrap_or(member).to_owned();
            // a LinkedHashMap by alias: a later import replaces the entry in place
            match single.iter_mut().find(|(a, _, _)| *a == alias) {
                Some(e) => *e = (alias, class.to_owned(), member.to_owned()),
                None => single.push((alias, class.to_owned(), member.to_owned())),
            }
        }
        let mut star: Vec<String> = Vec::new();
        for i in &m.static_star_imports {
            let class = i
                .text
                .trim_start_matches("import static ")
                .trim_end_matches(".*")
                .to_owned();
            if !star.contains(&class) {
                star.push(class);
            }
        }
        Imports { single, star }
    }
}

enum Cls<'u> {
    Src(&'u SourceClass),
    Ext(Rc<ClassFacts>),
    Unknown,
}

struct Method {
    is_static: bool,
    is_default: bool,
    params: Vec<String>,
    defaults: Vec<bool>,
}

pub struct Statics<'u, 'a> {
    pub unit: &'u Unit<'a>,
    pub module: usize,
}

impl<'u, 'a> Statics<'u, 'a> {
    fn cls(&self, name: &str) -> Cls<'u> {
        if let Some(c) = self.unit.classes.get(name) {
            return Cls::Src(c);
        }
        match self.unit.external(name) {
            Some(f) => Cls::Ext(f),
            None => Cls::Unknown,
        }
    }

    fn resolve_in(&self, src: &SourceClass, written: Option<&str>) -> String {
        match written {
            Some(w) => self.unit.resolve(w, src.module, Some(&src.name)).name,
            None => OBJECT.into(),
        }
    }

    fn declared(&self, class: &str, name: &str) -> Vec<Method> {
        match self.cls(class) {
            Cls::Src(src) => src
                .methods
                .iter()
                .filter(|m| m.name == name)
                .map(|m| Method {
                    is_static: m.is_static,
                    is_default: m.is_default,
                    params: m
                        .params
                        .iter()
                        .map(|(t, _)| self.resolve_in(src, t.as_deref()))
                        .collect(),
                    defaults: m.params.iter().map(|(_, d)| *d).collect(),
                })
                .collect(),
            Cls::Ext(f) => {
                let interface = f.modifiers & ACC_INTERFACE != 0;
                f.methods
                    .iter()
                    .filter(|m| m.name == name)
                    .map(|m| Method {
                        is_static: m.modifiers & ACC_STATIC != 0,
                        is_default: interface
                            && m.modifiers & (ACC_ABSTRACT | ACC_PUBLIC | ACC_STATIC) == ACC_PUBLIC,
                        params: m.parameters.iter().map(|p| p.ty.name.clone()).collect(),
                        defaults: vec![false; m.parameters.len()],
                    })
                    .collect()
            }
            Cls::Unknown => vec![],
        }
    }

    fn super_name(&self, name: &str) -> Option<String> {
        if name == OBJECT || is_primitive(name) {
            return None;
        }
        if component(name).is_some() {
            return Some(OBJECT.into());
        }
        match self.cls(name) {
            Cls::Src(src) => Some(self.unit.super_of(src).name),
            Cls::Ext(f) => f.super_class.as_ref().map(|s| s.name.clone()),
            Cls::Unknown => Some(OBJECT.into()),
        }
    }

    fn interfaces(&self, name: &str) -> Vec<String> {
        match self.cls(name) {
            Cls::Src(src) => src
                .interfaces_written
                .iter()
                .map(|i| self.unit.resolve(i, src.module, Some(&src.name)).name)
                .collect(),
            Cls::Ext(f) => f.interfaces.iter().map(|i| i.name.clone()).collect(),
            Cls::Unknown => vec![],
        }
    }

    fn is_interface(&self, name: &str) -> bool {
        match self.cls(name) {
            Cls::Src(src) => matches!(
                src.meta.keyword.as_deref(),
                Some("interface") | Some("@interface")
            ),
            Cls::Ext(f) => f.modifiers & ACC_INTERFACE != 0,
            Cls::Unknown => false,
        }
    }

    /// `ClassNode.getAllInterfaces()`.
    fn all_interfaces(&self, name: &str) -> Vec<String> {
        let mut set = Vec::new();
        if self.is_interface(name) {
            set.push(name.to_owned());
        }
        self.collect_interfaces(name, &mut set, 0);
        set
    }

    fn collect_interfaces(&self, name: &str, set: &mut Vec<String>, depth: usize) {
        if depth > 64 {
            return;
        }
        for face in self.interfaces(name) {
            if !set.contains(&face) {
                set.push(face.clone());
                self.collect_interfaces(&face, set, depth + 1);
            }
        }
    }

    /// The superclass chain from `name`, itself first.
    fn chain(&self, name: &str) -> Vec<String> {
        let mut out = vec![];
        let mut current = Some(name.to_owned());
        while let Some(c) = current {
            if out.len() > 64 {
                break;
            }
            current = self.super_name(&c);
            out.push(c);
        }
        out
    }

    /// `ClassNode.isDerivedFrom`.
    fn derived(&self, this: &str, ty: &str) -> bool {
        if this == "void" {
            return ty == "void";
        }
        if ty == OBJECT {
            return true;
        }
        if let (Some(a), Some(b)) = (component(this), component(ty))
            && b == OBJECT
            && !is_primitive(&a)
        {
            return true;
        }
        self.chain(this).iter().any(|n| same(ty, n))
    }

    /// `ClassNode.tryFindPossibleMethod(name, args) != null`.
    fn try_find(&self, class: &str, name: &str, args: &[(String, bool)]) -> bool {
        let n = args.len();
        let mut found: Option<Method> = None;
        for cn in self.chain(class) {
            for mn in self.declared(&cn, name) {
                if !compatible_count(&mn, n) {
                    continue;
                }
                if !(0..n).all(|i| self.compatible_type(&args[i].0, &mn, i)) {
                    continue;
                }
                match &found {
                    None => found = Some(mn),
                    Some(method) => {
                        if cn == class || method.params.len() != n {
                            return false;
                        }
                        // prefer the super method when it matches better
                        if !(0..n).all(|i| exact_compatible(method, &mn, i)) {
                            return false;
                        }
                    }
                }
            }
        }
        if found.is_none() && !self.interfaces(class).is_empty() {
            for face in self.all_interfaces(class) {
                for mn in self.declared(&face, name) {
                    // interface methods are public
                    if !mn.is_static
                        && compatible_count(&mn, n)
                        && (0..n).all(|i| self.compatible_type(&args[i].0, &mn, i))
                    {
                        return true;
                    }
                }
            }
        }
        found.is_some()
    }

    fn compatible_type(&self, arg: &str, m: &Method, i: usize) -> bool {
        let last = m.params.len().checked_sub(1);
        let direct = last.is_some_and(|l| i <= l) && self.derived(arg, &m.params[i]);
        let vararg = last.is_some_and(|l| {
            i >= l && vararg(m) && component(&m.params[l]).is_some_and(|c| self.derived(arg, &c))
        });
        direct || vararg
    }

    /// `ClassNode.hasPossibleMethod(name, args)`.
    fn has_possible_method(&self, class: &str, name: &str, n: usize) -> bool {
        for cn in self.chain(class) {
            if self
                .declared(&cn, name)
                .iter()
                .any(|m| !m.is_static && compatible_count(m, n))
            {
                return true;
            }
            for face in self.all_interfaces(&cn) {
                if self
                    .declared(&face, name)
                    .iter()
                    .any(|m| m.is_default && compatible_count(m, n))
                {
                    return true;
                }
            }
        }
        false
    }

    /// `ClassNodeUtils.hasPossibleStaticMethod`.
    fn has_possible_static_method(
        &self,
        class: &str,
        name: &str,
        args: &[(String, bool)],
        try_spread: bool,
    ) -> bool {
        let count = args.iter().filter(|(_, spread)| !spread).count();
        let found_spread = args.iter().any(|(_, spread)| *spread);
        for cn in self.chain(class) {
            for m in self.declared(&cn, name) {
                if !m.is_static {
                    continue;
                }
                let len = m.params.len();
                if try_spread && found_spread && len >= count {
                    return true;
                }
                if len == count {
                    return true;
                }
                if len > 0 && component(&m.params[len - 1]).is_some() {
                    if count + 1 >= len {
                        return true;
                    }
                    if try_spread && found_spread {
                        return true;
                    }
                }
                let non_default = m.defaults.iter().filter(|d| !**d).count();
                if count < len && non_default <= count {
                    return true;
                }
            }
        }
        // GROOVY-11104: the accessors Groovy generates for the class's own properties
        if let Cls::Src(src) = self.cls(class) {
            for (p, is_static, is_final, written) in &src.property_details {
                let boolean = written.as_deref() == Some("boolean");
                let getter = format!("{}{}", if boolean { "is" } else { "get" }, capitalize(p));
                if getter == name {
                    return *is_static;
                }
                if format!("set{}", capitalize(p)) == name {
                    return *is_static && !*is_final;
                }
            }
        }
        false
    }

    /// `ClassNodeUtils.hasPossibleStaticProperty`.
    fn has_possible_static_property(&self, class: &str, name: &str) -> bool {
        if !name.starts_with("get") && !name.starts_with("is") {
            return false;
        }
        let prop = prop_name(name);
        for cn in self.chain(class) {
            if let Cls::Src(src) = self.cls(&cn)
                && let Some((_, _, _, written)) = src
                    .property_details
                    .iter()
                    .find(|(p, is_static, _, _)| *p == prop && *is_static)
            {
                return name.starts_with("get") || written.as_deref() == Some("boolean");
            }
        }
        false
    }

    fn has_possible_static_member(&self, class: &str, call: &Call) -> bool {
        self.has_possible_static_method(class, call.name, &call.args, true)
            || (call.args.is_empty() && self.has_possible_static_property(class, call.name))
    }

    fn outer_classes(&self, class: &str) -> Vec<String> {
        let mut out = vec![];
        let mut name = class;
        while let Some(i) = name.rfind('$') {
            name = &name[..i];
            if self.unit.classes.contains_key(name) {
                out.push(name.to_owned());
            }
        }
        out
    }

    fn is_inner(&self, class: &str) -> bool {
        match self.unit.classes.get(class) {
            Some(src) => {
                src.kind == groovyls_syntax::ast::ClassKind::Inner && !src.meta.has("static")
            }
            None => false,
        }
    }

    fn is_trait(&self, class: &str) -> bool {
        self.unit
            .classes
            .get(class)
            .is_some_and(|c| c.meta.keyword.as_deref() == Some("trait"))
    }

    /// A class an import names, if Groovy would look in it (`isPrimaryClassNode() ||
    /// isResolved()`).
    fn import_class(&self, written: &str) -> Option<String> {
        if self.unit.classes.contains_key(written) {
            return Some(written.to_owned());
        }
        let t = self.unit.resolve(written, self.module, None);
        t.found.then_some(t.name)
    }

    /// Whether a class has a static field, property or accessor `name` could stand for.
    fn static_member_like(&self, class: &str, name: &str) -> bool {
        let prop = prop_name(name);
        for cn in self.chain(class) {
            match self.cls(&cn) {
                Cls::Src(src) => {
                    if src.static_fields.iter().any(|f| *f == name || *f == prop) {
                        return true;
                    }
                }
                Cls::Ext(f) => {
                    if f.fields.iter().any(|x| {
                        (x.name == name || x.name == prop) && x.modifiers & ACC_STATIC != 0
                    }) {
                        return true;
                    }
                }
                Cls::Unknown => {}
            }
        }
        let accessor = format!("get{}", capitalize(name));
        let is_accessor = format!("is{}", capitalize(name));
        [name, accessor.as_str(), is_accessor.as_str()]
            .iter()
            .any(|n| self.has_possible_static_method(class, n, &[], false))
    }

    /// `findStaticMethodImportFromModule`: `Some` when it decides.
    fn import_outcome(&self, call: &Call, imports: &Imports) -> Option<Outcome> {
        let accessor = is_accessor_name(call.name);
        if let Some((_, class, member)) = imports.single.iter().find(|(a, _, _)| a == call.name)
            && let Some(c) = self.import_class(class)
        {
            if self.has_possible_static_method(&c, member, &call.args, false) {
                return Some(Outcome::Static);
            }
            if self.static_member_like(&c, member) {
                return Some(Outcome::Unmodelled);
            }
        }
        if accessor {
            let prop = prop_name(call.name);
            let related = imports
                .single
                .iter()
                .any(|(a, _, _)| *a == call.name || *a == prop);
            if related {
                return Some(Outcome::Unmodelled);
            }
        }
        if let Some(src) = self.unit.classes.get(call.class)
            && src.meta.keyword.as_deref() == Some("enum")
            && imports.star.iter().any(|s| s == call.class)
        {
            return Some(Outcome::Unmodelled);
        }
        for class in &imports.star {
            let Some(c) = self.import_class(class) else {
                continue;
            };
            if self.has_possible_static_method(&c, call.name, &call.args, false) {
                return Some(Outcome::Static);
            }
            if self.static_member_like(&c, call.name) {
                return Some(Outcome::Unmodelled);
            }
        }
        None
    }

    fn decide_with(&self, call: &Call, imports: &Imports, special: bool) -> Outcome {
        let static_wrt = special || call.static_method;
        let this_or_super = if static_wrt {
            self.has_possible_static_method(call.class, call.name, &call.args, true)
        } else {
            self.try_find(call.class, call.name, &call.args)
        };
        if !this_or_super
            && !self
                .outer_classes(call.class)
                .iter()
                .any(|oc| self.try_find(oc, call.name, &call.args))
            && let Some(o) = self.import_outcome(call, imports)
        {
            return o;
        }
        if !call.constant_name {
            return Outcome::Keep;
        }
        if self.is_trait(call.class) {
            return Outcome::Unmodelled;
        }
        let found_instance =
            !static_wrt && self.has_possible_method(call.class, call.name, call.args.len());
        if self.is_inner(call.class) {
            if special && !found_instance {
                return Outcome::Unmodelled;
            }
        } else if (special || (!call.in_closure && !found_instance && call.name != "call"))
            && self.has_possible_static_member(call.class, call)
        {
            return Outcome::Static;
        }
        Outcome::Keep
    }

    /// What StaticImportVisitor makes of the call.
    pub fn decide(&self, call: &Call, imports: &Imports) -> Outcome {
        let plain = self.decide_with(call, imports, false);
        if call.maybe_special && self.decide_with(call, imports, true) != plain {
            return Outcome::Unmodelled;
        }
        plain
    }
}

fn compatible_count(m: &Method, n: usize) -> bool {
    let len = m.params.len();
    n == len || (len > 0 && n + 1 >= len && vararg(m))
}

fn vararg(m: &Method) -> bool {
    m.params.last().is_some_and(|p| component(p).is_some())
}

fn exact_compatible(matched: &Method, maybe: &Method, i: usize) -> bool {
    let Some(last) = maybe.params.len().checked_sub(1) else {
        return false;
    };
    let Some(mine) = matched.params.get(i) else {
        return false;
    };
    (i <= last && same(mine, &maybe.params[i]))
        || (i >= last
            && vararg(maybe)
            && component(&maybe.params[last]).is_some_and(|c| same(mine, &c)))
}

fn is_primitive(name: &str) -> bool {
    matches!(
        name,
        "int" | "long" | "short" | "byte" | "char" | "boolean" | "float" | "double" | "void"
    )
}

/// The component type of an array type name (`[Ljava.lang.String;`, `[I`, `Foo[]`).
fn component(name: &str) -> Option<String> {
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
fn same(a: &str, b: &str) -> bool {
    match (component(a), component(b)) {
        (Some(x), Some(y)) => same(&x, &y),
        (None, None) => a == b,
        _ => false,
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn is_accessor_name(name: &str) -> bool {
    let prefix = if name.starts_with("is") {
        2
    } else if name.starts_with("get") || name.starts_with("set") {
        3
    } else {
        return false;
    };
    name.len() > prefix
}

/// `getPropNameForAccessor`.
fn prop_name(name: &str) -> String {
    if !is_accessor_name(name) {
        return name.to_owned();
    }
    let prefix = if name.starts_with("is") { 2 } else { 3 };
    let rest = &name[prefix..];
    let mut c = rest.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessor_names_give_their_property() {
        assert_eq!(prop_name("getAge"), "age");
        assert_eq!(prop_name("isOn"), "on");
        assert_eq!(prop_name("get"), "get");
        assert_eq!(prop_name("run"), "run");
        assert!(!is_accessor_name("is"));
    }

    #[test]
    fn vararg_counts_as_in_groovy() {
        let m = Method {
            is_static: true,
            is_default: false,
            params: vec!["int".into(), "[Ljava.lang.String;".into()],
            defaults: vec![false, false],
        };
        assert!(compatible_count(&m, 1));
        assert!(compatible_count(&m, 2));
        assert!(compatible_count(&m, 5));
        assert!(!compatible_count(&m, 0));
    }

    #[test]
    fn static_import_text_parses() {
        let parse = |t: &str| {
            let rest = t.trim_start_matches("import static ");
            rest.rsplit_once('.')
                .map(|(c, m)| (c.to_owned(), m.to_owned()))
        };
        assert_eq!(
            parse("import static java.lang.Math.max"),
            Some(("java.lang.Math".into(), "max".into()))
        );
    }
}
