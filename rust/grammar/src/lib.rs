//! Unit 5 (ADR-018): Groovy 4.0.26's own grammar, so syntax errors come out exactly as Groovy
//! reports them. The lexer and parser ATNs are the ones generated from `GroovyLexer.g4` and
//! `GroovyParser.g4` (extracted into `data/grammar.json.gz` by `oracle/extract.sh`); this crate
//! ports the ANTLR runtime Groovy bundles (the `me.sunlan:antlr4-runtime` 4.13.2.6 fork) to run
//! them.

pub mod ast_checks;
pub mod atn;
pub mod chars;
pub mod deserialize;
pub mod dump;
pub mod errors;
pub mod interval;
pub mod lexer;
pub mod ll1;
pub mod parser;
pub mod pconfig;
pub mod pcontext;
mod predict;
pub mod semantic;
pub mod tokens;

use std::io::Read;
use std::sync::OnceLock;

use serde_json::Value;

static GRAMMAR: &[u8] = include_bytes!("../data/grammar.json.gz");

/// One generated recognizer (`GroovyLexer` or `GroovyParser`).
#[derive(Debug)]
pub struct Recognizer {
    pub atn: atn::Atn,
    pub rule_names: Vec<String>,
    pub literal_names: Vec<Option<String>>,
    pub symbolic_names: Vec<Option<String>>,
    /// Lexer only.
    pub mode_names: Vec<String>,
    /// Lexer only.
    pub channel_names: Vec<String>,
}

#[derive(Debug)]
pub struct Grammar {
    pub lexer: Recognizer,
    pub parser: Recognizer,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect()
}

/// Vocabulary names: the generator writes Java `null` entries, which the extraction kept as
/// the string "null".
fn names(v: &Value) -> Vec<Option<String>> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|s| s.as_str().filter(|s| *s != "null").map(str::to_owned))
        .collect()
}

fn recognizer(v: &Value) -> Result<Recognizer, String> {
    let serialized: Vec<u16> = v["atn"]
        .as_array()
        .ok_or("grammar data without an ATN")?
        .iter()
        .map(|c| c.as_u64().and_then(|c| u16::try_from(c).ok()))
        .collect::<Option<_>>()
        .ok_or("serialized ATN with a value that is not a char")?;
    Ok(Recognizer {
        atn: deserialize::deserialize(&serialized)?,
        rule_names: strings(&v["ruleNames"]),
        literal_names: names(&v["literalNames"]),
        symbolic_names: names(&v["symbolicNames"]),
        mode_names: strings(&v["modeNames"]),
        channel_names: strings(&v["channelNames"]),
    })
}

fn load() -> Result<Grammar, String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(GRAMMAR)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(Grammar {
        lexer: recognizer(&v["GroovyLexer"])?,
        parser: recognizer(&v["GroovyParser"])?,
    })
}

/// Groovy's grammar, deserialized once.
pub fn grammar() -> Result<&'static Grammar, String> {
    static CELL: OnceLock<Result<Grammar, String>> = OnceLock::new();
    CELL.get_or_init(load).as_ref().map_err(Clone::clone)
}
