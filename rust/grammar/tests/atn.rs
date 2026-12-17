//! Milestone 5b: the Rust deserializer must build the same lexer and parser ATNs as Groovy's
//! bundled ANTLR fork (`oracle/atn.json.gz`, made by `oracle/atn.sh`): every state, every
//! transition and optimized transition (with which ones are the same object), rules, modes,
//! decisions and lexer actions.

use std::io::Read;

use serde_json::Value;

fn oracle() -> Result<Value, String> {
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/oracle/atn.json.gz"))
        .map_err(|e| e.to_string())?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn first_difference(name: &str, oracle: &Value, mine: &Value) -> Option<String> {
    let (os, ms) = (oracle["states"].as_array()?, mine["states"].as_array()?);
    if os.len() != ms.len() {
        return Some(format!("{name}: {} states vs {}", os.len(), ms.len()));
    }
    for (o, m) in os.iter().zip(ms) {
        if o != m {
            return Some(format!("{name}: state\n  java {o}\n  rust {m}"));
        }
    }
    for key in [
        "grammarType",
        "maxTokenType",
        "hasUnicodeSMP",
        "rules",
        "modes",
        "decisions",
        "lexerActions",
    ] {
        if oracle[key] != mine[key] {
            return Some(format!("{name}: {key} {} vs {}", oracle[key], mine[key]));
        }
    }
    None
}

#[test]
fn atns_match_the_fork() -> Result<(), String> {
    let oracle = oracle()?;
    let g = groovyls_grammar::grammar()?;
    let mut failures = Vec::new();
    for (name, atn) in [("lexer", &g.lexer.atn), ("parser", &g.parser.atn)] {
        let mine = groovyls_grammar::dump::dump(atn);
        if let Some(d) = first_difference(name, &oracle[name], &mine) {
            failures.push(d);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}
