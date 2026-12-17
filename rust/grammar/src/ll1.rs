//! Which decisions the ANTLR tool generated as LL(1) code (a test of `LA(1)` against each
//! alternative's lookahead set) and which call `adaptivePredict`: the tool's
//! `LL1Analyzer.getDecisionLookahead` (global FOLLOW, no lookahead through predicates) and
//! `AnalysisPipeline.disjoint`, on the tool's ATN, where the stop state of a rule nothing calls
//! has an EOF transition (`addEOFTransitionToStartRules`; not serialized). Checked against the
//! decisions the generated `GroovyParser` passes to `adaptivePredict`.

use std::collections::HashSet;

use crate::atn::state_type::*;
use crate::atn::{Atn, TransitionKind};
use crate::interval::{EOF, IntervalSet};

const HIT_PRED: i32 = 0;

/// A return-state stack for the analysis (empty = `EMPTY_LOCAL`).
type Stack = Vec<usize>;

fn look(
    atn: &Atn,
    s: usize,
    ctx: &Stack,
    out: &mut IntervalSet,
    busy: &mut HashSet<(usize, Stack)>,
    called: &mut Vec<bool>,
) {
    if !busy.insert((s, ctx.clone())) {
        return;
    }
    let state = &atn.states[s];
    if state.kind == RULE_STOP {
        if let Some((&ret, parent)) = ctx.split_last() {
            let rule = state.rule_index as usize;
            let removed = called[rule];
            called[rule] = false;
            look(atn, ret, &parent.to_vec(), out, busy, called);
            if removed {
                called[rule] = true;
            }
            return;
        }
        if state.transitions.is_empty() {
            out.add(EOF, EOF);
        }
    }
    for &tid in &state.transitions {
        let t = &atn.transitions[tid];
        match &t.kind {
            TransitionKind::Rule {
                rule_index, follow, ..
            } => {
                let r = *rule_index as usize;
                if called[r] {
                    continue;
                }
                let mut child = ctx.clone();
                child.push(*follow);
                called[r] = true;
                look(atn, t.target, &child, out, busy, called);
                called[r] = false;
            }
            TransitionKind::Predicate { .. } | TransitionKind::Precedence(_) => {
                out.add(HIT_PRED, HIT_PRED);
            }
            TransitionKind::Epsilon { .. } | TransitionKind::Action { .. } => {
                look(atn, t.target, ctx, out, busy, called);
            }
            TransitionKind::Wildcard => out.add(1, atn.max_token_type),
            TransitionKind::NotSet(set) => {
                for x in 1..=atn.max_token_type {
                    if !set.contains(x) {
                        out.add(x, x);
                    }
                }
            }
            _ => {
                if let Some(l) = t.label() {
                    out.add_all(&l);
                }
            }
        }
    }
}

/// The lookahead set of each alternative of an LL(1) decision state, or `None` when the tool
/// generated `adaptivePredict` for it.
pub fn decision_look(atn: &Atn, s: usize) -> Option<Vec<IntervalSet>> {
    let state = &atn.states[s];
    let mut sets = Vec::new();
    let mut combined = IntervalSet::default();
    for &tid in &state.transitions {
        let mut set = IntervalSet::default();
        let mut called = vec![false; atn.rule_to_start.len()];
        look(
            atn,
            atn.transitions[tid].target,
            &Vec::new(),
            &mut set,
            &mut HashSet::new(),
            &mut called,
        );
        if set.is_empty() || set.contains(HIT_PRED) {
            return None;
        }
        if set
            .intervals
            .iter()
            .any(|&(a, b)| (a..=b).any(|x| combined.contains(x)))
        {
            return None;
        }
        combined.add_all(&set);
        sets.push(set);
    }
    Some(sets)
}
