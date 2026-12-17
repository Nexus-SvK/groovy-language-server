//! Milestone 5e: for every broken file, the syntax errors `groovyls_grammar::errors::build_cst`
//! collects must be the parse errors the Java server reported (`rust/syntax/broken/
//! diagnostics.jsonl`, from the server's compile of each file on its own): message, span and
//! fatality, in order. Resolution errors ("unable to resolve") come later in the compile and are
//! left out; files whose errors come from later checks are listed in `PENDING`.

use std::path::Path;

use serde_json::Value;

/// Not matching yet, with why.
const PENDING: &[(&str, &str)] = &[(
    "b0055_h_gen_anonlocal_dot.groovy",
    "ResolveVisitor: an instance of an abstract interface (resolution, not parsing)",
)];

#[test]
fn broken_files_give_groovys_syntax_errors() -> Result<(), String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../syntax/broken");
    let text = std::fs::read_to_string(dir.join("diagnostics.jsonl")).map_err(|e| e.to_string())?;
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
        let source = std::fs::read_to_string(dir.join(file)).map_err(|e| e.to_string())?;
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
        let pending = PENDING.iter().any(|(p, _)| *p == file);
        match (expected == mine, pending) {
            (true, true) => failures.push(format!("{file} now matches: remove it from PENDING")),
            (false, false) => {
                failures.push(format!("{file}:\n  java {expected:?}\n  rust {mine:?}"))
            }
            _ => {}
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
