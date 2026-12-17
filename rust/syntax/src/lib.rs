//! Groovy parser for the Rust language server (ADR-009): tree-sitter's Groovy grammar, lowered to
//! the AST Groovy 4.0.26 builds by the end of CONVERSION, and the Java server's node index over it.
//! Whether a file has syntax errors, and which, comes from Groovy's own grammar
//! (`groovyls-grammar`, ADR-018).

pub mod ast;
mod r#enum;
pub mod index;
mod lower;
mod pos;

use serde_json::{Value, json};

/// A parsed file: its AST, or nothing when the file has a syntax error (Groovy builds no AST
/// then, ADR-010).
pub struct Parsed {
    pub module: Option<ast::Module>,
    /// The first syntax error's position, if any (the parser oracle's `error`).
    pub error: Option<ast::Span>,
    /// The syntax errors Groovy collects while parsing (`AstBuilder.buildCST`), in order.
    pub errors: Vec<groovyls_grammar::errors::SyntaxError>,
}

/// Parses `text`; `script_name` is the file name without its extension (the script class name).
///
/// Groovy's grammar decides whether the file parses and with which errors. A file it accepts is
/// lowered from tree-sitter's tree, with the errors `AstBuilder` collects without stopping; where
/// tree-sitter's grammar rejects a file Groovy accepts, there is no AST.
pub fn parse(text: &str, script_name: &str) -> Result<Parsed, String> {
    let cst = groovyls_grammar::errors::build_cst(text)?;
    if !cst.parsed {
        let error = cst
            .errors
            .first()
            .map(|e| ast::Span::new(e.line, e.column, e.last_line, e.last_column));
        return Ok(Parsed {
            module: None,
            error: error.or(Some(ast::Span::NONE)),
            errors: cst.errors,
        });
    }
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&dekobon_tree_sitter_groovy::LANGUAGE.into())
        .map_err(|e| format!("cannot load the Groovy grammar: {e}"))?;
    let tree = parser
        .parse(text, None)
        .ok_or("tree-sitter returned no tree")?;
    // errors AstBuilder collects without stopping come with the AST
    let with_errors = |mut parsed: Parsed| {
        parsed.error = cst
            .errors
            .first()
            .map(|e| ast::Span::new(e.line, e.column, e.last_line, e.last_column));
        parsed.errors = cst.errors.clone();
        parsed
    };
    if !tree.root_node().has_error() {
        return Ok(with_errors(lower_tree(
            &mut parser,
            text,
            text,
            &tree,
            script_name,
            &[],
        )));
    }
    // The grammar has no enum constants with a body (`BLUE { ... }`). Blank those bodies out,
    // parse again, and lower each body on its own at its original position.
    let (masked, bodies) = r#enum::mask_constant_bodies(text);
    if !bodies.is_empty()
        && let Some(retry) = parser.parse(&masked, None)
        && !retry.root_node().has_error()
    {
        return Ok(with_errors(lower_tree(
            &mut parser,
            text,
            &masked,
            &retry,
            script_name,
            &bodies,
        )));
    }
    Ok(Parsed {
        module: None,
        error: None,
        errors: cst.errors,
    })
}

fn lower_tree(
    parser: &mut tree_sitter::Parser,
    original: &str,
    text: &str,
    tree: &tree_sitter::Tree,
    script_name: &str,
    bodies: &[(usize, usize)],
) -> Parsed {
    let root = tree.root_node();
    let lowerer = lower::Lowerer::new(text, script_name);
    for &(start, end) in bodies {
        let isolated = r#enum::isolate_body(original, start, end);
        if let Some(body_tree) = parser.parse(&isolated, None)
            && let Some(class) =
                lower::Lowerer::new(&isolated, script_name).body_class(body_tree.root_node())
        {
            lowerer.add_enum_body(start, class);
        }
    }
    let mut lowerer = lowerer;
    let mut module = lowerer.module(root);
    module.trailing_dot = has_trailing_dot(root, text);
    Parsed {
        module: Some(module),
        error: None,
        errors: Vec::new(),
    }
}

/// Whether a member-access dot ends a line and `new`, `class`, `this` or `super` starts the
/// next: Groovy reads a qualified form there (`x.new Object()`) the lowering does not build. Other
/// keywords after such a dot become command calls in the lowering (`b.def(c = a.next)`).
fn has_trailing_dot(root: tree_sitter::Node, text: &str) -> bool {
    // the shapes the lowering does not read as Groovy does (ADR-023)
    const KEYWORDS: &[&str] = &["new", "class", "this", "super"];
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if !n.is_named() && matches!(n.kind(), "." | "?." | "*." | ".@" | ".&" | "*.@" | "?.@") {
            let end = n.end_byte();
            let next = n.next_sibling().map_or(text.len(), |s| s.start_byte());
            if text.get(end..next).is_some_and(|gap| gap.contains('\n')) {
                let word: String = text
                    .get(next..)
                    .unwrap_or_default()
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                    .collect();
                if KEYWORDS.contains(&word.as_str()) {
                    return true;
                }
            }
        }
        let mut cursor = n.walk();
        stack.extend(n.children(&mut cursor));
    }
    false
}

/// The same JSON the parser oracle (`rust/syntax/oracle/AstDump.java`) prints for a file.
pub fn dump(file: &str, parsed: &Parsed) -> Value {
    let error = parsed.error.map(|s| {
        json!({"line": s.line, "column": s.column, "lastLine": s.last_line, "lastColumn": s.last_column})
    });
    let nodes: Vec<Value> = parsed
        .module
        .as_ref()
        .map(index::index)
        .unwrap_or_default()
        .into_iter()
        .map(|e| {
            let mut n = json!({
                "kind": e.kind,
                "line": e.span.line,
                "column": e.span.column,
                "lastLine": e.span.last_line,
                "lastColumn": e.span.last_column,
                "parent": match e.parent {
                    index::Parent::None => json!(-1),
                    index::Parent::Index(i) => json!(i),
                    index::Parent::Synthetic(k) => json!(format!("synthetic {k}")),
                },
            });
            if let Some(name) = e.name {
                n["name"] = json!(name);
            }
            n
        })
        .collect();
    json!({"file": file, "error": error, "nodes": nodes})
}
