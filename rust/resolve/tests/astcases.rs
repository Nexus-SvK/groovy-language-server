//! Milestone 5f through the whole compile: each file of rust/grammar/astcases/, compiled alone,
//! must publish the syntax errors the Java server reports (rust/grammar/oracle/astcases.jsonl):
//! AstBuilder's errors, including those it collects without stopping (the compile then goes on
//! to resolution), and the resolution errors after them.

use std::path::Path;

use groovyls_classpath::ClassPath;
use groovyls_resolve::{Source, compile};
use serde_json::Value;

const JDK: &str = "/usr/lib/jvm/temurin-21-jdk";

/// Not matching yet, with why.
const PENDING: &[(&str, &str)] = &[];

#[test]
fn astcases_compile_like_the_java_server() -> Result<(), String> {
    if !Path::new(JDK).exists() {
        eprintln!("skipped: the oracle's JDK ({JDK}) is not installed");
        return Ok(());
    }
    let grammar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../grammar");
    let oracle = std::fs::read_to_string(grammar.join("oracle/astcases.jsonl"))
        .map_err(|e| e.to_string())?;
    let jdk = groovyls_classpath::jdk::find_jdk(Some(Path::new(JDK))).map(|(j, _)| j);
    let (cp, _) = ClassPath::open(jdk, &[]).map_err(|e| e.to_string())?;
    let mut failures = Vec::new();
    for line in oracle.lines() {
        let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let file = v["file"].as_str().ok_or("no file")?;
        let expected: Vec<String> = v["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| {
                let m = e["message"].as_str().unwrap_or_default();
                format!(
                    "{}:{}-{}:{} {}",
                    e["line"],
                    e["column"],
                    e["lastLine"],
                    e["lastColumn"],
                    m.split('\n').next().unwrap_or(m)
                )
            })
            .collect();
        let text = std::fs::read_to_string(grammar.join("astcases").join(file))
            .map_err(|e| e.to_string())?;
        let compiled = compile(
            &[Source {
                path: file.to_owned(),
                text,
            }],
            &cp,
        );
        let mine: Vec<String> = compiled
            .errors
            .iter()
            .filter(|e| e.kind == "syntax")
            .map(|e| {
                let s = e.span.unwrap_or(groovyls_syntax::ast::Span::NONE);
                let m = e.message.as_str();
                format!(
                    "{}:{}-{}:{} {}",
                    s.line,
                    s.column,
                    s.last_line,
                    s.last_column,
                    m.split('\n').next().unwrap_or(m)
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
        Err(failures.join("\n"))
    }
}
