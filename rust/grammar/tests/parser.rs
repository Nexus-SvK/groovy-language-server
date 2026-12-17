//! Milestone 5d: the Rust parser must do what Groovy 4.0.26's generated parser does
//! (`oracle/parse.json.gz`, made by `oracle/parse.sh`): for each file and each phase (SLL, then
//! LL when SLL fails) the same `adaptivePredict` calls with the same results, the same way the
//! phase ends, the same listener errors, the same number of tokens read and the same parse tree.

use std::io::Read;
use std::path::Path;

use groovyls_grammar::lexer::LexError;
use groovyls_grammar::parser::{Mode, Outcome, RecKind, Unwind};
use serde_json::{Value, json};

fn oracle() -> Result<Value, String> {
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/oracle/parse.json.gz"))
        .map_err(|e| e.to_string())?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn outcome(o: &Outcome, rules_of: &dyn Fn(usize) -> usize) -> Value {
    let (u, cancelled) = match o {
        Outcome::Ok => return json!("ok"),
        Outcome::Failed(Unwind::Cancel(e)) => (Some(e), true),
        Outcome::Failed(Unwind::Recog(e)) => (Some(e), false),
        Outcome::Failed(Unwind::Fatal(LexError::Syntax {
            message,
            line,
            column,
        })) => {
            return json!({"kind": "GroovySyntaxError", "cancelled": false, "message": message,
                          "line": line, "column": column, "source": 0});
        }
        Outcome::Failed(Unwind::Fatal(e)) => return json!({"kind": format!("{e:?}")}),
    };
    let Some(e) = u else {
        return Value::Null;
    };
    let mut v = json!({
        "cancelled": cancelled,
        "offending": e.offending.map_or(-2, |o| o as i64),
        "state": e.state,
    });
    if let Some(c) = e.ctx {
        v["rule"] = json!(rules_of(c));
    }
    match &e.kind {
        RecKind::NoViableAlt { start } => {
            v["kind"] = json!("NoViableAltException");
            v["start"] = json!(start);
            v["message"] = Value::Null;
        }
        RecKind::InputMismatch => {
            v["kind"] = json!("InputMismatchException");
            v["message"] = Value::Null;
        }
        RecKind::FailedPredicate { predicate } => {
            v["kind"] = json!("FailedPredicateException");
            v["predicate"] = json!(predicate);
            v["message"] = json!(format!("failed predicate: {{{predicate}}}?"));
        }
        RecKind::LexerNoViableAlt => {
            v["kind"] = json!("LexerNoViableAltException");
            v["message"] = Value::Null;
        }
    }
    v
}

fn run(text: &str) -> Result<Value, String> {
    let g = groovyls_grammar::grammar()?;
    let info = groovyls_grammar::parser::info()?;
    let parsed = groovyls_grammar::parser::parse(g, info, text);
    let p = &parsed.parser;
    // `getRuleIndex()` of the context class: a `baseContext` rule reports its base rule
    let rules_of = |c: usize| info.context_rule(p.ctxs[c].rule);
    let phases: Vec<Value> = parsed
        .phases
        .iter()
        .map(|ph| {
            json!({
                "mode": if ph.mode == Mode::Sll { "SLL" } else { "LL" },
                "trace": ph.trace,
                "outcome": outcome(&ph.outcome, &rules_of),
            })
        })
        .collect();
    let errors: Vec<Value> = p
        .all_errors()
        .iter()
        .map(|e| json!([e.source, e.line, e.column, e.message]))
        .collect();
    let mut out = json!({"phases": phases, "errors": errors, "tokens": p.tokens.size()});
    if let Some(root) = parsed.tree {
        out["tree"] = json!(p.dump(root));
    }
    Ok(out)
}

fn first_difference(o: &Value, m: &Value) -> Option<String> {
    let (op, mp) = (o["phases"].as_array()?, m["phases"].as_array()?);
    for (i, (a, b)) in op.iter().zip(mp).enumerate() {
        let (ta, tb) = (a["trace"].as_array()?, b["trace"].as_array()?);
        for (j, (x, y)) in ta.iter().zip(tb).enumerate() {
            if x != y {
                return Some(format!("phase {i} prediction {j}: java {x} rust {y}"));
            }
        }
        if ta.len() != tb.len() {
            return Some(format!(
                "phase {i}: {} predictions vs {}; next java {:?} rust {:?}",
                ta.len(),
                tb.len(),
                ta.get(tb.len()),
                tb.get(ta.len())
            ));
        }
        if a["outcome"] != b["outcome"] {
            return Some(format!(
                "phase {i} outcome: java {} rust {}",
                a["outcome"], b["outcome"]
            ));
        }
    }
    if op.len() != mp.len() {
        return Some(format!("{} phases vs {}", op.len(), mp.len()));
    }
    for key in ["errors", "tokens", "tree"] {
        if o.get(key) != m.get(key) {
            let (a, b) = (
                o.get(key).map(Value::to_string).unwrap_or_default(),
                m.get(key).map(Value::to_string).unwrap_or_default(),
            );
            let at = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
            let from = at.saturating_sub(60);
            return Some(format!(
                "{key} differ at {at}: java …{} rust …{}",
                a.chars().skip(from).take(160).collect::<String>(),
                b.chars().skip(from).take(160).collect::<String>()
            ));
        }
    }
    None
}

#[test]
fn parses_like_groovy() -> Result<(), String> {
    let oracle = oracle()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let files = oracle.as_object().ok_or("oracle is not an object")?;
    let only = std::env::var("PARSE_ONLY").ok();
    let mut failures = Vec::new();
    let mut checked = 0;
    for (file, expected) in files {
        if only.as_ref().is_some_and(|o| !file.contains(o.as_str())) {
            continue;
        }
        checked += 1;
        let text = std::fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
        let mine = run(&text)?;
        if let Some(d) = first_difference(expected, &mine) {
            failures.push(format!("{file}: {d}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} of {checked} files differ:\n{}",
            failures.len(),
            failures.join("\n")
        ))
    }
}
