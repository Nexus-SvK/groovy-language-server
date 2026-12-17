//! Dumps the same JSON as `oracle/ClassOracle.java`, from the Rust reader.
//!
//!   dump classes <out.json> --jdk <java home> <jar>... -- <class>...
//!   dump index <out.json> --jdk <java home> [<jar>...]

use std::path::PathBuf;
use std::process::ExitCode;

use groovyls_classpath::groovy::{ClassFacts, MethodFacts, TypeFacts};
use groovyls_classpath::{ClassIndex, ClassPath, class_facts_for, jdk};
use serde_json::{Map, Value, json};

fn type_json(t: &TypeFacts) -> Value {
    let mut o = Map::new();
    o.insert("name".into(), json!(t.name));
    o.insert("nameWithoutPackage".into(), json!(t.name_without_package));
    if t.placeholder {
        o.insert("placeholder".into(), json!(true));
    }
    if let Some(c) = &t.component {
        o.insert("componentType".into(), type_json(c));
    }
    Value::Object(o)
}

fn method_json(m: &MethodFacts) -> Value {
    let mut o = Map::new();
    o.insert("name".into(), json!(m.name));
    o.insert("modifiers".into(), json!(m.modifiers));
    if let Some(r) = &m.return_type {
        o.insert("returnType".into(), type_json(r));
    }
    let params: Vec<Value> = m
        .parameters
        .iter()
        .map(|p| json!({"name": p.name, "type": type_json(&p.ty)}))
        .collect();
    o.insert("parameters".into(), Value::Array(params));
    Value::Object(o)
}

fn class_json(requested: &str, c: &ClassFacts) -> Value {
    let node = match c.kind {
        groovyls_classpath::NodeKind::Decompiled => "DecompiledClassNode",
        groovyls_classpath::NodeKind::Reflected => "ClassNode",
    };
    json!({
        "requested": requested,
        "node": node,
        "name": c.name,
        "nameWithoutPackage": c.name_without_package,
        "packageName": c.package_name,
        "modifiers": c.modifiers,
        "isInterface": c.is_interface(),
        "isEnum": c.is_enum(),
        "isAbstract": c.is_abstract(),
        "isSyntheticPublic": false,
        "superClass": c.super_class.as_ref().map(type_json),
        "interfaces": c.interfaces.iter().map(type_json).collect::<Vec<_>>(),
        "fields": c.fields.iter().map(|f| json!({"name": f.name, "modifiers": f.modifiers, "type": type_json(&f.ty)})).collect::<Vec<_>>(),
        "properties": Vec::<String>::new(),
        "methods": c.methods.iter().map(method_json).collect::<Vec<_>>(),
        "constructors": c.constructors.iter().map(method_json).collect::<Vec<_>>(),
    })
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mode, out) = match (args.first(), args.get(1)) {
        (Some(m), Some(o)) => (m.clone(), PathBuf::from(o)),
        _ => {
            return Err(
                "usage: dump classes|index <out.json> --jdk <home> <jar>... [-- <class>...]".into(),
            );
        }
    };
    let mut jdk_home = None;
    let mut jars = Vec::new();
    let mut classes = Vec::new();
    let mut after = false;
    let mut it = args[2..].iter();
    while let Some(a) = it.next() {
        if after {
            classes.push(a.clone());
        } else if a == "--" {
            after = true;
        } else if a == "--jdk" {
            jdk_home = it.next().map(PathBuf::from);
        } else {
            jars.push(PathBuf::from(a));
        }
    }
    let jdk = match &jdk_home {
        Some(h) => Some(jdk::jdk_at(h).ok_or_else(|| format!("no JDK at {}", h.display()))?),
        None => jdk::find_jdk(None).map(|(j, _)| j),
    };
    let home = jdk.as_ref().map(|j| j.home.display().to_string());
    let (cp, errors) = ClassPath::open(jdk, &jars).map_err(|e| e.to_string())?;
    for e in errors {
        eprintln!("warning: {e}");
    }
    let mut root = Map::new();
    root.insert("java.home".into(), json!(home));
    if mode == "classes" {
        let mut list = Vec::new();
        for c in &classes {
            match class_facts_for(&cp, c).map_err(|e| format!("{c}: {e}"))? {
                Some(f) => list.push(class_json(c, &f)),
                None => list.push(json!({"requested": c, "unresolved": true})),
            }
        }
        root.insert("classes".into(), Value::Array(list));
    } else {
        let index = ClassIndex::build(&cp).map_err(|e| e.to_string())?;
        let mut classes = Map::new();
        for (name, e) in &index.classes {
            classes.insert(
                name.clone(),
                json!({"simpleName": e.simple_name, "packageName": e.package_name, "isInterface": e.is_interface, "isEnum": e.is_enum}),
            );
        }
        let mut modules = Map::new();
        if let Some(g) = cp.module_graph() {
            for (m, l) in &g.boot_layer {
                let l = match l {
                    groovyls_classpath::modules::Loader::Boot => "boot",
                    groovyls_classpath::modules::Loader::Platform => "platform",
                    groovyls_classpath::modules::Loader::App => "app",
                };
                modules.insert(m.clone(), json!(l));
            }
        }
        root.insert(
            "index".into(),
            json!({"classes": classes, "packages": index.packages, "bootLayerModules": modules}),
        );
    }
    let text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
    std::fs::write(&out, text).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
