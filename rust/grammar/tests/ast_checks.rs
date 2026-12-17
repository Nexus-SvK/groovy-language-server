//! Milestone 5f: for every file in astcases/ (one per AstBuilder check ported, with cases that
//! must pass), the syntax errors must be the ones Groovy reports (`oracle/astcases.jsonl`, made
//! by `oracle/astcases.sh`): message, span and fatality, in order. Resolution errors ("unable to
//! resolve") come later in the compile and are left out.

use std::path::Path;

use serde_json::Value;

#[test]
fn astbuilder_checks_match_groovy() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text =
        std::fs::read_to_string(root.join("oracle/astcases.jsonl")).map_err(|e| e.to_string())?;
    let mut failures = Vec::new();
    let mut n = 0;
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let file = v["file"].as_str().ok_or("no file")?;
        n += 1;
        let expected: Vec<String> = v["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| {
                e["kind"] == "syntax"
                    && !e["message"]
                        .as_str()
                        .is_some_and(|m| m.starts_with("unable to resolve"))
            })
            .map(|e| {
                format!(
                    "{}:{}-{}:{} fatal={} {}",
                    e["line"],
                    e["column"],
                    e["lastLine"],
                    e["lastColumn"],
                    e["fatal"],
                    e["message"]
                )
            })
            .collect();
        let source =
            std::fs::read_to_string(root.join("astcases").join(file)).map_err(|e| e.to_string())?;
        let cst = groovyls_grammar::errors::build_cst(&source)?;
        let mine: Vec<String> = cst
            .errors
            .iter()
            .map(|e| {
                format!(
                    "{}:{}-{}:{} fatal={} {}",
                    e.line,
                    e.column,
                    e.last_line,
                    e.last_column,
                    e.fatal,
                    Value::String(e.message.clone())
                )
            })
            .collect();
        if expected != mine {
            failures.push(format!("{file}:\n  java {expected:?}\n  rust {mine:?}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} of {n} files differ:\n{}",
            failures.len(),
            failures.join("\n")
        ))
    }
}
