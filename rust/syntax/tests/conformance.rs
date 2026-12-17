//! ADR-009 conformance: every corpus file's dump must equal what the Groovy 4.0.26 oracle printed
//! (`corpus/<file>.oracle.json`, made by `oracle/build.sh`). Files the lowering does not cover yet
//! are listed in `PENDING`; a pending file that starts to match fails the test, so the list only
//! shrinks.

use std::fs;
use std::path::Path;

/// Not matching yet, with what is missing (see rust/MAP.md, unit 2).
const PENDING: &[(&str, &str)] = &[(
    "h_trailing_dot_new.groovy",
    "`x.` with `new Object()` on the next line: Groovy reads a qualified creation, the lowering \
     two statements (ADR-023; the module is marked `trailing_dot`)",
)];

#[test]
fn corpus_matches_the_groovy_oracle() -> Result<(), String> {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus");
    let mut files: Vec<_> = fs::read_dir(&corpus)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "groovy"))
        .collect();
    files.sort();
    let mut failures = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let oracle_text = fs::read_to_string(corpus.join(format!("{stem}.oracle.json")))
            .map_err(|e| format!("{name}: {e}"))?;
        let oracle: serde_json::Value =
            serde_json::from_str(&oracle_text).map_err(|e| e.to_string())?;
        let parsed = groovyls_syntax::parse(&text, stem)?;
        let mine = groovyls_syntax::dump(name, &parsed);
        let same = mine["nodes"] == oracle["nodes"]
            && mine["error"].is_null() == oracle["error"].is_null();
        let pending = PENDING.iter().any(|(f, _)| *f == name);
        match (same, pending) {
            (true, true) => failures.push(format!("{name} now matches: remove it from PENDING")),
            (false, false) => failures.push(format!(
                "{name} differs from the oracle (run oracle/diff.py)"
            )),
            _ => {}
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
