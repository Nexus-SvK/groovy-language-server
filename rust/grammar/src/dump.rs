//! The ATN in the shape `oracle/AtnStructure.java` prints, to compare the port with the fork.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::atn::state_type::*;
use crate::atn::{Atn, LexerAction, Transition, TransitionKind};

fn describe(atn: &Atn, t: &Transition) -> String {
    let base = format!("{}>{}", t.serialization_type(), atn.states[t.target].number);
    match &t.kind {
        TransitionKind::Epsilon {
            outermost_precedence_return,
        } => format!("{base}:{outermost_precedence_return}"),
        TransitionKind::Range { from, to } => format!("{base}:{from},{to}"),
        TransitionKind::Rule {
            rule_index,
            precedence,
            follow,
            tail_call,
            optimized_tail_call,
        } => format!("{base}:{rule_index},{precedence},{follow},{tail_call},{optimized_tail_call}"),
        TransitionKind::Predicate {
            rule_index,
            pred_index,
            ctx_dependent,
        } => format!("{base}:{rule_index},{pred_index},{ctx_dependent}"),
        TransitionKind::Atom(l) => format!("{base}:{l}"),
        TransitionKind::Action {
            rule_index,
            action_index,
            ctx_dependent,
        } => format!("{base}:{rule_index},{action_index},{ctx_dependent}"),
        TransitionKind::Set(s) | TransitionKind::NotSet(s) => format!("{base}:{s}"),
        TransitionKind::Precedence(p) => format!("{base}:{p}"),
        TransitionKind::Wildcard => base,
    }
}

fn action(a: &LexerAction) -> String {
    let text = match a {
        LexerAction::Channel(c) => format!("channel({c})"),
        LexerAction::Custom {
            rule_index,
            action_index,
        } => format!("custom({rule_index},{action_index})"),
        LexerAction::Mode(m) => format!("mode({m})"),
        LexerAction::More => "more".to_owned(),
        LexerAction::PopMode => "popMode".to_owned(),
        LexerAction::PushMode(m) => format!("pushMode({m})"),
        LexerAction::Skip => "skip".to_owned(),
        LexerAction::Type(t) => format!("type({t})"),
    };
    format!("{}:{text}", a.ordinal())
}

fn num(s: Option<usize>) -> i64 {
    s.map_or(-1, |n| n as i64)
}

pub fn dump(atn: &Atn) -> Value {
    let mut ids: HashMap<usize, usize> = HashMap::new();
    let list = |ts: &[usize], ids: &mut HashMap<usize, usize>| -> Value {
        Value::Array(
            ts.iter()
                .map(|&t| {
                    let next = ids.len();
                    let id = *ids.entry(t).or_insert(next);
                    json!(format!("{id}|{}", describe(atn, &atn.transitions[t])))
                })
                .collect(),
        )
    };
    let states: Vec<Value> = atn
        .states
        .iter()
        .map(|s| {
            let mut j = Map::new();
            j.insert("n".into(), json!(s.number));
            j.insert("type".into(), json!(s.kind));
            j.insert("rule".into(), json!(s.rule_index));
            j.insert("eps".into(), json!(s.epsilon_only));
            if s.is_decision() {
                j.insert("decision".into(), json!(s.decision));
                j.insert("nonGreedy".into(), json!(s.non_greedy));
                j.insert("sll".into(), json!(s.sll));
            }
            if s.is_block_start() {
                j.insert("end".into(), json!(num(s.end_state)));
            }
            if s.kind == BLOCK_END {
                j.insert("start".into(), json!(num(s.start_state)));
            }
            if matches!(s.kind, LOOP_END | PLUS_BLOCK_START | STAR_LOOP_ENTRY) {
                j.insert("loopBack".into(), json!(num(s.loop_back)));
            }
            if s.kind == STAR_LOOP_ENTRY {
                j.insert(
                    "precedenceDecision".into(),
                    json!(s.precedence_rule_decision),
                );
                if let Some(bits) = &s.precedence_loopbacks {
                    j.insert("precedenceLoopbacks".into(), json!(bits));
                }
            }
            if s.kind == RULE_START {
                j.insert("stop".into(), json!(num(s.stop_state)));
                j.insert("precedenceRule".into(), json!(s.is_precedence_rule));
                j.insert("leftFactored".into(), json!(s.left_factored));
            }
            j.insert("t".into(), list(&s.transitions, &mut ids));
            if let Some(opt) = &s.optimized {
                j.insert("opt".into(), list(opt, &mut ids));
            }
            Value::Object(j)
        })
        .collect();
    let rules: Vec<Value> = (0..atn.rule_to_start.len())
        .map(|i| {
            let mut r = json!({"start": atn.rule_to_start[i], "stop": atn.rule_to_stop[i]});
            if let Some(tt) = &atn.rule_to_token_type {
                r["tokenType"] = json!(tt[i]);
            }
            r
        })
        .collect();
    json!({
        "grammarType": atn.grammar_type as u8,
        "maxTokenType": atn.max_token_type,
        "hasUnicodeSMP": atn.has_unicode_smp,
        "states": states,
        "rules": rules,
        "modes": atn.mode_to_start,
        "decisions": atn.decision_to_state,
        "lexerActions": atn.lexer_actions.iter().map(action).collect::<Vec<_>>(),
    })
}
