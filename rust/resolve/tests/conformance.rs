//! Unit 4 conformance: every corpus case, compiled by the Rust resolver, must give the same nodes
//! (kind, position, parent, name), the same facts and the same "unable to resolve" errors as the
//! resolution oracle (`corpus/<case>/oracle.json`, made by `oracle/build.sh` on Temurin 21).
//! Cases not covered yet are in `PENDING`; a pending case that starts to match fails the test.

use std::fs;
use std::path::Path;

use serde_json::Value;

const JDK: &str = "/usr/lib/jvm/temurin-21-jdk";

/// Cases whose Java run crashed: not held to the Java output (ADR-017). Listed by name so a new
/// crash does not go unnoticed.
const EXCLUDED: &[(&str, &str)] = &[(
    "h_declarations",
    "ADR-017: Groovy crashes in CANONICALIZATION (a class implementing a trait)",
)];

/// Not matching yet, with what is missing (see rust/resolve/README.md).
const PENDING: &[(&str, &str)] = &[(
    "Manual.completion.state",
    "`b.` with `def c = a.next` on the next line: Groovy reads the command call \
     `b.def(c = a.next)`, tree-sitter a declaration of `c` typed `b.def` (the module is marked \
     `trailing_dot`, and navigation leaves it to Java)",
)];

fn unresolved(errors: &Value) -> Vec<(String, Value, Value)> {
    let mut out: Vec<(String, Value, Value)> = errors
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let m = e["message"].as_str()?;
            m.starts_with("unable to resolve").then(|| {
                (
                    m.split('\n').next().unwrap_or(m).to_owned(),
                    e["line"].clone(),
                    e["column"].clone(),
                )
            })
        })
        .collect();
    out.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    out
}

/// The diagnostics the Java server publishes for "unable to resolve" errors: file, 0-based range,
/// severity, message (the oracle's errors converted as `handleErrorCollector` does).
fn resolution_diagnostics(oracle: &Value) -> Vec<String> {
    let root = oracle["root"]
        .as_str()
        .unwrap_or_default()
        .trim_start_matches("file://")
        .to_owned();
    let pos = |l: i64, c: i64| -> Option<(i64, i64)> {
        if l == -1 {
            return None;
        }
        let c = if c == -1 { 0 } else { c };
        Some((if l > 0 { l - 1 } else { l }, if c > 0 { c - 1 } else { c }))
    };
    let mut out: Vec<String> = oracle["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            e["kind"] == "syntax"
                && e["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("unable to resolve"))
        })
        .map(|e| {
            let n = |k: &str| e[k].as_i64().unwrap_or(-1);
            let range = match (
                pos(n("line"), n("column")),
                pos(n("lastLine"), n("lastColumn")),
            ) {
                (Some((a, b)), Some((c, d))) => [a, b, c, d],
                _ => [0, 0, 0, 0],
            };
            let source = e["source"].as_str().unwrap_or_default();
            let file = source.strip_prefix(&root).unwrap_or(source);
            let severity = if e["fatal"].as_bool().unwrap_or(false) {
                1
            } else {
                2
            };
            format!(
                "{file} {range:?} {severity} {:?}",
                e["message"].as_str().unwrap_or_default()
            )
        })
        .collect();
    out.sort();
    out
}

fn my_resolution_diagnostics(mine: &Value) -> Vec<String> {
    let mut out: Vec<String> = mine["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| {
            d["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("unable to resolve"))
        })
        .map(|d| {
            let r: Vec<i64> = d["range"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect();
            format!(
                "{} {:?} {} {:?}",
                d["file"].as_str().unwrap_or_default(),
                [
                    r.first().copied().unwrap_or(0),
                    r.get(1).copied().unwrap_or(0),
                    r.get(2).copied().unwrap_or(0),
                    r.get(3).copied().unwrap_or(0)
                ],
                d["severity"],
                d["message"].as_str().unwrap_or_default()
            )
        })
        .collect();
    out.sort();
    out
}

/// The first difference between the oracle's and the Rust dump, if any.
fn difference(oracle: &Value, mine: &Value) -> Option<String> {
    let files = |v: &Value| v["files"].as_array().cloned().unwrap_or_default();
    let (of, mf) = (files(oracle), files(mine));
    if of.len() != mf.len() {
        return Some(format!("{} files vs {}", of.len(), mf.len()));
    }
    for (o, m) in of.iter().zip(&mf) {
        if o["file"] != m["file"] {
            return Some(format!("file order: {} vs {}", o["file"], m["file"]));
        }
        let (on, mn) = (
            o["nodes"].as_array().cloned().unwrap_or_default(),
            m["nodes"].as_array().cloned().unwrap_or_default(),
        );
        if on.len() != mn.len() {
            return Some(format!("{}: {} nodes vs {}", o["file"], on.len(), mn.len()));
        }
        for (i, (a, b)) in on.iter().zip(&mn).enumerate() {
            if let Some(obj) = a.as_object() {
                for (k, v) in obj {
                    if b.get(k) != Some(v) {
                        return Some(format!(
                            "{} node {i} {}: {k} {v} vs {:?}",
                            o["file"],
                            a["kind"],
                            b.get(k)
                        ));
                    }
                }
            }
        }
    }
    let (oe, me) = (unresolved(&oracle["errors"]), unresolved(&mine["errors"]));
    if oe != me {
        return Some(format!("errors {oe:?} vs {me:?}"));
    }
    let (od, md) = (
        resolution_diagnostics(oracle),
        my_resolution_diagnostics(mine),
    );
    (od != md).then(|| format!("diagnostics {od:?} vs {md:?}"))
}

#[test]
fn corpus_matches_the_resolution_oracle() -> Result<(), String> {
    if !Path::new(JDK).exists() {
        eprintln!("skipped: the oracle's JDK ({JDK}) is not installed");
        return Ok(());
    }
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus");
    let mut cases: Vec<_> = fs::read_dir(&corpus)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    cases.sort();
    let mut failures = Vec::new();
    for case in cases.iter().filter(|c| c.join("oracle.json").exists()) {
        let name = case
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        let oracle: Value = serde_json::from_str(
            &fs::read_to_string(case.join("oracle.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let excluded = EXCLUDED.iter().any(|(e, _)| *e == name);
        match (oracle["crash"].is_null(), excluded) {
            (false, true) => continue,
            (false, false) => {
                failures.push(format!(
                    "{name}: Groovy crashed in the oracle; list it in EXCLUDED (ADR-017)"
                ));
                continue;
            }
            (true, true) => {
                failures.push(format!(
                    "{name}: no longer crashes; remove it from EXCLUDED"
                ));
                continue;
            }
            (true, false) => {}
        }
        let root = oracle["root"].as_str().ok_or("oracle without root")?;
        let mine = groovyls_resolve::case::compile_case(case, root, Some(Path::new(JDK)))?;
        let pending = PENDING.iter().any(|(p, _)| *p == name);
        match (difference(&oracle, &mine), pending) {
            (None, true) => failures.push(format!("{name} now matches: remove it from PENDING")),
            (Some(d), false) => failures.push(format!("{name}: {d}")),
            _ => {}
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
