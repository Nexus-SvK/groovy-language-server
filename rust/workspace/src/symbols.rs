//! `DocumentSymbolProvider` and `WorkspaceSymbolProvider`: `SymbolInformation` for the indexed
//! classes (including type references such as a superclass), methods, constructors, fields and
//! properties. `None` where the Java provider throws (a member with no enclosing class): the
//! Java server's own answer is used then.

use serde_json::{Value, json};

use crate::uri;
use crate::visitor::{Node, Visitor};

const ACC_INTERFACE: i64 = 0x0200;

/// `instanceof ClassNode`: the index names Groovy's subclasses (`InnerClassNode`,
/// `EnumConstantClassNode`) by their own class.
fn is_class(n: &Node) -> bool {
    n.kind.ends_with("ClassNode")
}
const ACC_ENUM: i64 = 0x4000;

/// `GroovyLanguageServerUtils.createGroovyPosition`.
fn position(line: i64, column: i64) -> Option<Value> {
    if line == -1 {
        return None;
    }
    let column = if column == -1 { 0 } else { column };
    let l = if line > 0 { line - 1 } else { line };
    let c = if column > 0 { column - 1 } else { column };
    Some(json!({"line": l, "character": c}))
}

/// `astNodeToRange`.
fn range(n: &Node) -> Option<Value> {
    let start = position(n.line, n.column)?;
    let end = position(n.last_line, n.last_column).unwrap_or_else(|| start.clone());
    Some(json!({"start": start, "end": end}))
}

/// `astNodeToSymbolKind`.
fn kind(n: &Node) -> i64 {
    if is_class(n) {
        if n.modifiers & ACC_INTERFACE != 0 {
            11
        } else if n.modifiers & ACC_ENUM != 0 {
            10
        } else {
            5
        }
    } else if matches!(n.kind.as_str(), "MethodNode" | "ConstructorNode") {
        6
    } else {
        8
    }
}

fn is_symbol(n: &Node) -> bool {
    is_class(n)
        || matches!(
            n.kind.as_str(),
            "MethodNode" | "ConstructorNode" | "FieldNode" | "PropertyNode"
        )
}

/// `getEnclosingNodeOfType(node, ClassNode.class)`'s name: `Ok(None)` when there is none (Java
/// then throws), `Err(())` when it is a node the index does not have.
fn enclosing_class(nodes: &[Node], mut i: usize) -> Result<Option<String>, ()> {
    loop {
        let n = &nodes[i];
        if is_class(n) {
            return Ok(n.name.clone());
        }
        match &n.parent {
            Some(Ok(p)) if *p < nodes.len() => i = *p,
            Some(Err(kind)) if kind.ends_with("ClassNode") => return Err(()),
            _ => return Ok(None),
        }
    }
}

/// One `SymbolInformation`; `Ok(None)` when the node has no location, `Err` when Java throws.
fn symbol(nodes: &[Node], i: usize, uri: &str) -> Result<Option<Value>, ()> {
    let n = &nodes[i];
    let container = if is_class(n) {
        None
    } else {
        match enclosing_class(nodes, i)? {
            Some(name) => Some(name),
            None => return Err(()), // classNode.getName() on null
        }
    };
    let Some(r) = range(n) else {
        return Ok(None);
    };
    let mut s = json!({
        "name": n.name.clone().unwrap_or_default(),
        "kind": kind(n),
        "location": {"uri": uri, "range": r},
    });
    if let Some(c) = container {
        s["containerName"] = json!(c);
    }
    Ok(Some(s))
}

/// `textDocument/documentSymbol`: locations carry the request's URI.
/// A file whose tree may not have Groovy's shape (a trailing-dot member access, ADR-023).
fn unmodelled(file: &crate::visitor::FileNodes) -> bool {
    file.nodes
        .iter()
        .any(|n| n.kind == "ModuleNode" && n.facts["unmodelled"].as_bool() == Some(true))
}

pub fn document_symbols(visitor: Option<&Visitor>, request_uri: &str) -> Option<Value> {
    let Some(v) = visitor else {
        return Some(json!([]));
    };
    let Some(file) = v.get(&uri::key(request_uri)) else {
        return Some(json!([]));
    };
    if unmodelled(file) {
        return None;
    }
    let mut out = Vec::new();
    for (i, n) in file.nodes.iter().enumerate() {
        if !is_symbol(n) {
            continue;
        }
        if let Some(s) = symbol(&file.nodes, i, request_uri).ok()? {
            out.push(s);
        }
    }
    Some(Value::Array(out))
}

/// `workspace/symbol`: names containing the query, ignoring case; locations carry each source's
/// URI.
pub fn workspace_symbols(visitor: Option<&Visitor>, query: &str) -> Option<Value> {
    let Some(v) = visitor else {
        return Some(json!([]));
    };
    if v.files.iter().any(unmodelled) {
        return None;
    }
    let query = query.to_lowercase();
    let mut out = Vec::new();
    for file in &v.files {
        for (i, n) in file.nodes.iter().enumerate() {
            if !is_symbol(n) {
                continue;
            }
            let Some(name) = &n.name else {
                continue;
            };
            if !name.to_lowercase().contains(&query) {
                continue;
            }
            if let Some(s) = symbol(&file.nodes, i, &file.uri).ok()? {
                out.push(s);
            }
        }
    }
    Some(Value::Array(out))
}
