//! Tables embedded in the binary, generated with the class oracle on Temurin 21
//! (`oracle/tables.py`):
//!
//! - Groovy's own classes that the Java server resolves (ADR-015). Its compiler's class loader
//!   sits on the JDK platform loader, so of Groovy's classes only the ones `ClassHelper` builds in
//!   resolve: `Closure`, `GString`, `Script`, `Range`, ... (9 in Groovy 4.0.26).
//! - The member order of the reflection-backed core JDK types (ADR-016): HotSpot's order, which
//!   no class file records.

use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

use serde_json::Value;

use crate::groovy::{ClassFacts, FieldFacts, MethodFacts, NodeKind, ParamFacts, TypeFacts};

static GROOVY_CLASSES: &[u8] = include_bytes!("../data/groovy-classes.json.gz");
static CORE_ORDER: &[u8] = include_bytes!("../data/core-order.json.gz");

fn gunzip(bytes: &[u8]) -> Option<Value> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_string(&mut text)
        .ok()?;
    serde_json::from_str(&text).ok()
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn u32_of(v: &Value, key: &str) -> u32 {
    v.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0)
}

fn type_facts(v: &Value) -> TypeFacts {
    let mut t = TypeFacts::new(str_of(v, "name"), true);
    t.name_without_package = str_of(v, "nameWithoutPackage");
    t.placeholder = v
        .get("placeholder")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    t.component = v.get("componentType").map(|c| Box::new(type_facts(c)));
    t
}

fn method_facts(v: &Value) -> MethodFacts {
    MethodFacts {
        name: str_of(v, "name"),
        modifiers: u32_of(v, "modifiers"),
        return_type: v.get("returnType").map(type_facts),
        parameters: v
            .get("parameters")
            .and_then(Value::as_array)
            .map(|ps| {
                ps.iter()
                    .map(|p| ParamFacts {
                        name: str_of(p, "name"),
                        ty: p
                            .get("type")
                            .map(type_facts)
                            .unwrap_or_else(|| TypeFacts::new(String::new(), true)),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn list<T>(v: &Value, key: &str, f: impl Fn(&Value) -> T) -> Vec<T> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().map(f).collect())
        .unwrap_or_default()
}

fn class_facts(v: &Value) -> ClassFacts {
    ClassFacts {
        kind: NodeKind::Reflected,
        name: str_of(v, "name"),
        name_without_package: str_of(v, "nameWithoutPackage"),
        package_name: v
            .get("packageName")
            .and_then(Value::as_str)
            .map(str::to_owned),
        modifiers: u32_of(v, "modifiers"),
        super_class: v.get("superClass").filter(|s| !s.is_null()).map(type_facts),
        interfaces: list(v, "interfaces", type_facts),
        fields: list(v, "fields", |f| FieldFacts {
            name: str_of(f, "name"),
            modifiers: u32_of(f, "modifiers"),
            ty: f
                .get("type")
                .map(type_facts)
                .unwrap_or_else(|| TypeFacts::new(String::new(), true)),
        }),
        methods: list(v, "methods", method_facts),
        constructors: list(v, "constructors", method_facts),
    }
}

fn groovy_table() -> &'static HashMap<String, ClassFacts> {
    static TABLE: OnceLock<HashMap<String, ClassFacts>> = OnceLock::new();
    TABLE.get_or_init(|| {
        gunzip(GROOVY_CLASSES)
            .and_then(|v| v.get("classes").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .map(|c| (str_of(c, "name"), class_facts(c)))
            .collect()
    })
}

/// A Groovy class the Java server resolves from its own Groovy jar, if `name` is one.
pub fn groovy_class(name: &str) -> Option<ClassFacts> {
    groovy_table().get(name).cloned()
}

/// `returnType name(paramType,...)`, the key of a member in the order table (bridge methods
/// share name and parameters and differ in return type).
fn signature(m: &MethodFacts) -> String {
    let params: Vec<&str> = m.parameters.iter().map(|p| p.ty.name.as_str()).collect();
    let ret = m
        .return_type
        .as_ref()
        .map(|t| t.name.as_str())
        .unwrap_or_default();
    format!("{ret} {}({})", m.name, params.join(","))
}

type Order = HashMap<String, (Vec<String>, Vec<String>)>;

fn order_table() -> &'static Order {
    static TABLE: OnceLock<Order> = OnceLock::new();
    TABLE.get_or_init(|| {
        let strings = |v: &Value, key: &str| -> Vec<String> {
            list(v, key, |s| s.as_str().unwrap_or_default().to_owned())
        };
        gunzip(CORE_ORDER)
            .and_then(|v| v.get("order").and_then(Value::as_object).cloned())
            .unwrap_or_default()
            .iter()
            .map(|(name, o)| {
                (
                    name.clone(),
                    (strings(o, "methods"), strings(o, "constructors")),
                )
            })
            .collect()
    })
}

/// Puts the methods and constructors of a reflection-backed core type in the recorded HotSpot
/// order. Members the table does not know (another JDK) keep their class-file order, after the
/// known ones.
pub fn apply_core_order(c: &mut ClassFacts) {
    let Some((methods, constructors)) = order_table().get(&c.name) else {
        return;
    };
    let sort = |members: &mut Vec<MethodFacts>, order: &[String]| {
        let rank: HashMap<&str, usize> = order
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect();
        // A stable sort keeps unknown members in class-file order after the known ones.
        members.sort_by_key(|m| {
            rank.get(signature(m).as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
    };
    sort(&mut c.methods, methods);
    sort(&mut c.constructors, constructors);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groovy_table_has_the_classes_java_resolves() {
        let closure = groovy_class("groovy.lang.Closure");
        assert!(closure.as_ref().is_some_and(|c| !c.methods.is_empty()));
        assert!(groovy_class("groovy.lang.GString").is_some());
        // Not resolvable in the Java server: its compiler cannot see the rest of the Groovy jar.
        assert!(groovy_class("groovy.transform.CompileStatic").is_none());
    }

    #[test]
    fn order_table_covers_the_core_types() {
        for name in ["java.lang.String", "java.lang.Object", "java.util.List"] {
            assert!(order_table().contains_key(name), "{name}");
        }
    }
}
