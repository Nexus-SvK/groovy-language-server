//! Milestone 5d: the decisions the Rust LL(1) analysis leaves to `adaptivePredict` must be
//! exactly those the generated `GroovyParser` calls `adaptivePredict` for
//! (`oracle/adaptive-decisions.json`, from its bytecode by `oracle/adaptive.sh`).

#[test]
fn ll1_split_matches_the_generated_parser() -> Result<(), String> {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/oracle/adaptive-decisions.json"
    ))
    .map_err(|e| e.to_string())?;
    let expected: Vec<usize> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let g = groovyls_grammar::grammar()?;
    let info = groovyls_grammar::parser::info()?;
    let atn = &g.parser.atn;
    let mine: Vec<usize> = (0..atn.decision_to_state.len())
        .filter(|&d| {
            atn.states[atn.decision_to_state[d]].transitions.len() > 1 && info.ll1[d].is_none()
        })
        .collect();
    if mine == expected {
        Ok(())
    } else {
        Err(format!("java {expected:?}\nrust {mine:?}"))
    }
}
