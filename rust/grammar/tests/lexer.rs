//! Milestone 5c: the Rust lexer must give the same token stream as Groovy 4.0.26's
//! `GroovyLangLexer` (`oracle/tokens.json.gz`, made by `oracle/tokens.sh`) for every corpus,
//! broken and lexcases file: each token's type, channel, start, stop, line, column and text, the
//! errors the listener got and the exception that stopped the lexer.

use std::io::Read;
use std::path::Path;

use groovyls_grammar::lexer::{LexError, Lexer};
use serde_json::{Value, json};

fn oracle() -> Result<Value, String> {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/oracle/tokens.json.gz"
    ))
    .map_err(|e| e.to_string())?;
    let mut text = String::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// The token stream in the oracle's shape.
fn lex(text: &str) -> Result<Value, String> {
    let g = groovyls_grammar::grammar()?;
    let mut lexer = Lexer::new(&g.lexer, text);
    let mut tokens = Vec::new();
    let mut exception = None;
    loop {
        match lexer.next_token() {
            Ok(t) => {
                let text = lexer.token_text(&t);
                tokens.push(json!([
                    t.ty, t.channel, t.start, t.stop, t.line, t.column, text
                ]));
                if t.ty == -1 {
                    break;
                }
            }
            Err(e) => {
                exception = Some(match e {
                    LexError::NoViableAlt => {
                        json!({"kind": "LexerNoViableAltException", "message": null})
                    }
                    LexError::Syntax {
                        message,
                        line,
                        column,
                    } => {
                        json!({"kind": "GroovySyntaxError", "message": message, "line": line, "column": column})
                    }
                    LexError::Other(m) => json!({"kind": m}),
                });
                break;
            }
        }
    }
    let errors: Vec<Value> = lexer
        .errors
        .iter()
        .map(|(l, c, m)| json!([l, c, m]))
        .collect();
    let mut out = json!({"tokens": tokens, "errors": errors});
    if let Some(e) = exception {
        out["exception"] = e;
    }
    Ok(out)
}

fn first_difference(oracle: &Value, mine: &Value) -> Option<String> {
    let (ot, mt) = (oracle["tokens"].as_array()?, mine["tokens"].as_array()?);
    for (i, (o, m)) in ot.iter().zip(mt).enumerate() {
        if o != m {
            return Some(format!("token {i}: java {o} rust {m}"));
        }
    }
    if ot.len() != mt.len() {
        return Some(format!(
            "{} tokens vs {}; next java {:?} rust {:?}",
            ot.len(),
            mt.len(),
            ot.get(mt.len()),
            mt.get(ot.len())
        ));
    }
    for key in ["errors", "exception"] {
        if oracle.get(key) != mine.get(key) {
            return Some(format!(
                "{key}: java {:?} rust {:?}",
                oracle.get(key),
                mine.get(key)
            ));
        }
    }
    None
}

#[test]
fn token_streams_match_groovy() -> Result<(), String> {
    let oracle = oracle()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let files = oracle.as_object().ok_or("oracle is not an object")?;
    let mut failures = Vec::new();
    for (file, expected) in files {
        let text = std::fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
        let mine = lex(&text)?;
        if let Some(d) = first_difference(expected, &mine) {
            failures.push(format!("{file}: {d}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} of {} files differ:\n{}",
            failures.len(),
            files.len(),
            failures.join("\n")
        ))
    }
}
