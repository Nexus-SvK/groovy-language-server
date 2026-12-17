//! `ATNDeserializer.deserialize` of the ANTLR fork Groovy bundles, with the default options
//! Groovy uses (`verifyATN`, no rule bypass transitions, `optimize`): the serialized ATN, then
//! the optimizer passes (`inlineSetRules`, `combineChainedEpsilons`, `optimizeSets`, repeated
//! until nothing changes) and `identifyTailCalls`.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::atn::state_type::*;
use crate::atn::{Atn, GrammarType, LexerAction, State, Transition, TransitionKind};
use crate::interval::{EOF, IntervalSet};

const SERIALIZED_VERSION: i32 = 3;
/// `SUPPORTED_UUIDS`, oldest first: BASE_SERIALIZED_UUID, ADDED_LEXER_ACTIONS, ADDED_UNICODE_SMP.
const SUPPORTED_UUIDS: [&str; 3] = [
    "E4178468-DF95-44D0-AD87-F22A5D5FB6D3",
    "AB35191A-1603-487E-B75A-479B831EAF6D",
    "C23FEA89-0605-4f51-AFB8-058BCAB8C91B",
];
const ADDED_LEXER_ACTIONS: usize = 1;
const ADDED_UNICODE_SMP: usize = 2;

fn parse_uuid(s: &str) -> (u64, u64) {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    let most = u64::from_str_radix(&hex[..16], 16).unwrap_or(0);
    let least = u64::from_str_radix(&hex[16..], 16).unwrap_or(0);
    (most, least)
}

struct Reader {
    data: Vec<u16>,
    p: usize,
}

impl Reader {
    fn int(&mut self) -> Result<i32, String> {
        let v = self.at(self.p)?;
        self.p += 1;
        Ok(v)
    }

    fn at(&self, i: usize) -> Result<i32, String> {
        self.data
            .get(i)
            .map(|&c| i32::from(c))
            .ok_or_else(|| "serialized ATN ends early".to_owned())
    }

    fn int32(&mut self) -> Result<i32, String> {
        let lo = self.at(self.p)?;
        let hi = self.at(self.p + 1)?;
        self.p += 2;
        Ok(lo | (hi << 16))
    }

    fn long(&mut self) -> Result<u64, String> {
        let lo = u64::from(self.int32()? as u32);
        let hi = u64::from(self.int32()? as u32);
        Ok(lo | (hi << 32))
    }
}

fn state_kind_valid(kind: i32) -> Result<u8, String> {
    u8::try_from(kind)
        .ok()
        .filter(|k| (BASIC..=LOOP_END).contains(k))
        .ok_or_else(|| format!("The specified state type {kind} is not valid."))
}

/// Deserializes the serialized ATN (the generated recognizer's `_serializedATN`, as chars).
pub fn deserialize(serialized: &[u16]) -> Result<Atn, String> {
    // Every value but the version is shifted by +2 in the serialized form.
    let data: Vec<u16> = serialized
        .iter()
        .enumerate()
        .map(|(i, &c)| if i == 0 { c } else { c.wrapping_sub(2) })
        .collect();
    let mut r = Reader { data, p: 0 };
    let version = r.int()?;
    if version != SERIALIZED_VERSION {
        return Err(format!(
            "Could not deserialize ATN with version {version} (expected {SERIALIZED_VERSION})."
        ));
    }
    let least = r.long()?;
    let most = r.long()?;
    let uuid = SUPPORTED_UUIDS
        .iter()
        .position(|u| parse_uuid(u) == (most, least))
        .ok_or("Could not deserialize ATN with an unsupported UUID")?;
    let supports_lexer_actions = uuid >= ADDED_LEXER_ACTIONS;

    let grammar_type = match r.int()? {
        0 => GrammarType::Lexer,
        1 => GrammarType::Parser,
        t => return Err(format!("unknown grammar type {t}")),
    };
    let max_token_type = r.int()?;
    let mut atn = Atn {
        grammar_type,
        max_token_type,
        states: Vec::new(),
        transitions: Vec::new(),
        rule_to_start: Vec::new(),
        rule_to_stop: Vec::new(),
        rule_to_token_type: None,
        mode_to_start: Vec::new(),
        decision_to_state: Vec::new(),
        lexer_actions: Vec::new(),
        has_unicode_smp: false,
    };

    // STATES
    let mut loop_back_numbers = Vec::new();
    let mut end_state_numbers = Vec::new();
    let nstates = r.int()?;
    for _ in 0..nstates {
        let stype = r.int()?;
        if stype == i32::from(INVALID) {
            return Err("invalid (null) states are not supported".to_owned());
        }
        let mut rule_index = r.int()?;
        if rule_index == 0xFFFF {
            rule_index = -1;
        }
        let kind = state_kind_valid(stype)?;
        let s = State::new(kind, rule_index);
        let n = atn.states.len();
        if kind == LOOP_END {
            loop_back_numbers.push((n, r.int()? as usize));
        } else if s.is_block_start() {
            end_state_numbers.push((n, r.int()? as usize));
        }
        atn.add_state(s);
    }
    let nstates = atn.states.len();
    let check = |n: usize| -> Result<usize, String> {
        if n < nstates {
            Ok(n)
        } else {
            Err(format!("state {n} out of range"))
        }
    };
    for (s, n) in loop_back_numbers {
        atn.states[s].loop_back = Some(check(n)?);
    }
    for (s, n) in end_state_numbers {
        atn.states[s].end_state = Some(check(n)?);
    }
    for _ in 0..r.int()? {
        let n = check(r.int()? as usize)?;
        atn.states[n].non_greedy = true;
    }
    for _ in 0..r.int()? {
        let n = check(r.int()? as usize)?;
        atn.states[n].sll = true;
    }
    for _ in 0..r.int()? {
        let n = check(r.int()? as usize)?;
        atn.states[n].is_precedence_rule = true;
    }

    // RULES
    let nrules = r.int()? as usize;
    let mut token_types = Vec::new();
    for _ in 0..nrules {
        let s = check(r.int()? as usize)?;
        atn.states[s].left_factored = r.int()? != 0;
        atn.rule_to_start.push(s);
        if grammar_type == GrammarType::Lexer {
            let mut token_type = r.int()?;
            if token_type == 0xFFFF {
                token_type = EOF;
            }
            token_types.push(token_type);
            if !supports_lexer_actions {
                r.int()?;
            }
        }
    }
    if grammar_type == GrammarType::Lexer {
        atn.rule_to_token_type = Some(token_types);
    }
    atn.rule_to_stop = vec![usize::MAX; nrules];
    for n in 0..nstates {
        if atn.states[n].kind == RULE_STOP {
            let rule = atn.states[n].rule_index as usize;
            atn.rule_to_stop[rule] = n;
            let start = atn.rule_to_start[rule];
            atn.states[start].stop_state = Some(n);
        }
    }

    // MODES
    for _ in 0..r.int()? {
        let s = check(r.int()? as usize)?;
        atn.mode_to_start.push(s);
    }

    // SETS
    let mut sets: Vec<IntervalSet> = Vec::new();
    read_sets(&mut r, &mut sets, false)?;
    if uuid >= ADDED_UNICODE_SMP {
        let before = sets.len();
        read_sets(&mut r, &mut sets, true)?;
        atn.has_unicode_smp = sets.len() > before;
    }

    // EDGES
    for _ in 0..r.int()? {
        let src = check(r.int()? as usize)?;
        let trg = check(r.int()? as usize)?;
        let ttype = r.int()?;
        let (arg1, arg2, arg3) = (r.int()?, r.int()?, r.int()?);
        let t = edge(&atn, ttype, trg, arg1, arg2, arg3, &sets)?;
        atn.add_transition(src, t);
    }

    // Return edges of rule stop states (not serialized), in first-seen order.
    let mut seen = HashSet::new();
    let mut returns = Vec::new();
    for n in 0..nstates {
        let s = &atn.states[n];
        let returning_to_left_factored =
            s.rule_index >= 0 && atn.states[atn.rule_to_start[s.rule_index as usize]].left_factored;
        for &t in &s.transitions {
            let t = &atn.transitions[t];
            let TransitionKind::Rule {
                precedence, follow, ..
            } = t.kind
            else {
                continue;
            };
            let target_rule = atn.states[t.target].rule_index;
            let start = &atn.states[atn.rule_to_start[target_rule as usize]];
            if !start.left_factored && returning_to_left_factored {
                continue;
            }
            let outermost = if start.is_precedence_rule && precedence == 0 {
                target_rule
            } else {
                -1
            };
            let key = (target_rule, follow, outermost);
            if seen.insert(key) {
                returns.push(key);
            }
        }
    }
    for (rule, follow, outermost) in returns {
        let stop = atn.rule_to_stop[rule as usize];
        atn.add_transition(
            stop,
            Transition {
                target: follow,
                kind: TransitionKind::Epsilon {
                    outermost_precedence_return: outermost,
                },
            },
        );
    }

    for n in 0..nstates {
        if atn.states[n].is_block_start() {
            let end = atn.states[n]
                .end_state
                .ok_or("block start without end state")?;
            if atn.states[end].start_state.is_some() {
                return Err("block end shared by two block starts".to_owned());
            }
            atn.states[end].start_state = Some(n);
        }
        let kind = atn.states[n].kind;
        if kind == PLUS_LOOP_BACK || kind == STAR_LOOP_BACK {
            let wanted = if kind == PLUS_LOOP_BACK {
                PLUS_BLOCK_START
            } else {
                STAR_LOOP_ENTRY
            };
            let targets: Vec<usize> = atn.states[n]
                .transitions
                .iter()
                .map(|&t| atn.transitions[t].target)
                .collect();
            for target in targets {
                if atn.states[target].kind == wanted {
                    atn.states[target].loop_back = Some(n);
                }
            }
        }
    }

    // DECISIONS
    let ndecisions = r.int()?;
    for i in 0..ndecisions {
        let s = check(r.int()? as usize)?;
        atn.decision_to_state.push(s);
        atn.states[s].decision = i;
    }

    // LEXER ACTIONS
    if grammar_type == GrammarType::Lexer {
        if !supports_lexer_actions {
            return Err("legacy lexer actions are not supported".to_owned());
        }
        for _ in 0..r.int()? {
            let kind = r.int()?;
            let mut d1 = r.int()?;
            if d1 == 0xFFFF {
                d1 = -1;
            }
            let mut d2 = r.int()?;
            if d2 == 0xFFFF {
                d2 = -1;
            }
            atn.lexer_actions.push(match kind {
                0 => LexerAction::Channel(d1),
                1 => LexerAction::Custom {
                    rule_index: d1,
                    action_index: d2,
                },
                2 => LexerAction::Mode(d1),
                3 => LexerAction::More,
                4 => LexerAction::PopMode,
                5 => LexerAction::PushMode(d1),
                6 => LexerAction::Skip,
                7 => LexerAction::Type(d1),
                _ => {
                    return Err(format!(
                        "The specified lexer action type {kind} is not valid."
                    ));
                }
            });
        }
    }

    mark_precedence_decisions(&mut atn);
    verify(&atn)?;

    loop {
        let mut count = inline_set_rules(&mut atn)?;
        count += combine_chained_epsilons(&mut atn);
        count += optimize_sets(&mut atn);
        if count == 0 {
            break;
        }
    }
    verify(&atn)?;
    identify_tail_calls(&mut atn);
    Ok(atn)
}

fn read_sets(r: &mut Reader, sets: &mut Vec<IntervalSet>, smp: bool) -> Result<(), String> {
    for _ in 0..r.int()? {
        let nintervals = r.int()?;
        let mut set = IntervalSet::default();
        if r.int()? != 0 {
            set.add(EOF, EOF);
        }
        for _ in 0..nintervals {
            let (a, b) = if smp {
                (r.int32()?, r.int32()?)
            } else {
                (r.int()?, r.int()?)
            };
            set.add(a, b);
        }
        sets.push(set);
    }
    Ok(())
}

/// `edgeFactory`.
fn edge(
    atn: &Atn,
    ttype: i32,
    target: usize,
    arg1: i32,
    arg2: i32,
    arg3: i32,
    sets: &[IntervalSet],
) -> Result<Transition, String> {
    let set = |i: i32| -> Result<IntervalSet, String> {
        sets.get(i as usize)
            .cloned()
            .ok_or_else(|| format!("set {i} out of range"))
    };
    let (target, kind) = match ttype {
        1 => (
            target,
            TransitionKind::Epsilon {
                outermost_precedence_return: -1,
            },
        ),
        2 => (
            target,
            TransitionKind::Range {
                from: if arg3 != 0 { EOF } else { arg1 },
                to: arg2,
            },
        ),
        // The target of a rule transition is the rule's start state; `trg` is the follow state.
        3 => {
            let start = arg1 as usize;
            if start >= atn.states.len() {
                return Err(format!("rule start {start} out of range"));
            }
            (
                start,
                TransitionKind::Rule {
                    rule_index: arg2,
                    precedence: arg3,
                    follow: target,
                    tail_call: false,
                    optimized_tail_call: false,
                },
            )
        }
        4 => (
            target,
            TransitionKind::Predicate {
                rule_index: arg1,
                pred_index: arg2,
                ctx_dependent: arg3 != 0,
            },
        ),
        10 => (target, TransitionKind::Precedence(arg1)),
        5 => (
            target,
            TransitionKind::Atom(if arg3 != 0 { EOF } else { arg1 }),
        ),
        6 => (
            target,
            TransitionKind::Action {
                rule_index: arg1,
                action_index: arg2,
                ctx_dependent: arg3 != 0,
            },
        ),
        7 => (target, TransitionKind::Set(set(arg1)?)),
        8 => (target, TransitionKind::NotSet(set(arg1)?)),
        9 => (target, TransitionKind::Wildcard),
        _ => return Err("The specified transition type is not valid.".to_owned()),
    };
    Ok(Transition { target, kind })
}

/// `markPrecedenceDecisions`.
fn mark_precedence_decisions(atn: &mut Atn) {
    // rule index -> the rule's precedence decision (a later one replaces an earlier one)
    let mut decisions: HashMap<i32, usize> = HashMap::new();
    for n in 0..atn.states.len() {
        let s = &atn.states[n];
        if s.kind != STAR_LOOP_ENTRY
            || !atn.states[atn.rule_to_start[s.rule_index as usize]].is_precedence_rule
        {
            continue;
        }
        let Some(&last) = s.transitions.last() else {
            continue;
        };
        let maybe_loop_end = &atn.states[atn.transitions[last].target];
        if maybe_loop_end.kind == LOOP_END
            && maybe_loop_end.epsilon_only
            && maybe_loop_end
                .transitions
                .first()
                .is_some_and(|&t| atn.states[atn.transitions[t].target].kind == RULE_STOP)
        {
            decisions.insert(s.rule_index, n);
            let s = &mut atn.states[n];
            s.precedence_rule_decision = true;
            s.precedence_loopbacks = Some(Vec::new());
        }
    }
    for (rule, state) in decisions {
        let stop = atn.rule_to_stop[rule as usize];
        let mut bits: Vec<usize> = atn.states[stop]
            .transitions
            .iter()
            .map(|&t| &atn.transitions[t])
            .filter(|t| {
                matches!(
                    t.kind,
                    TransitionKind::Epsilon {
                        outermost_precedence_return: -1
                    }
                )
            })
            .map(|t| t.target)
            .collect();
        bits.sort_unstable();
        bits.dedup();
        atn.states[state].precedence_loopbacks = Some(bits);
    }
}

/// `verifyATN`.
fn verify(atn: &Atn) -> Result<(), String> {
    let fail = |n: usize| Err(format!("ATN verification failed at state {n}"));
    let target_kind = |s: &State, i: usize| -> Option<u8> {
        s.transitions
            .get(i)
            .map(|&t| atn.states[atn.transitions[t].target].kind)
    };
    for s in &atn.states {
        let n = s.number;
        let ntrans = s.transitions.len();
        if !(s.epsilon_only || ntrans <= 1) {
            return fail(n);
        }
        if s.kind == PLUS_BLOCK_START && s.loop_back.is_none() {
            return fail(n);
        }
        if s.kind == STAR_LOOP_ENTRY {
            if s.loop_back.is_none() || ntrans != 2 {
                return fail(n);
            }
            match (target_kind(s, 0), target_kind(s, 1)) {
                (Some(STAR_BLOCK_START), Some(LOOP_END)) if !s.non_greedy => {}
                (Some(LOOP_END), Some(STAR_BLOCK_START)) if s.non_greedy => {}
                _ => return fail(n),
            }
        }
        if s.kind == STAR_LOOP_BACK && (ntrans != 1 || target_kind(s, 0) != Some(STAR_LOOP_ENTRY)) {
            return fail(n);
        }
        if s.kind == LOOP_END && s.loop_back.is_none() {
            return fail(n);
        }
        if s.kind == RULE_START && s.stop_state.is_none() {
            return fail(n);
        }
        if s.is_block_start() && s.end_state.is_none() {
            return fail(n);
        }
        if s.kind == BLOCK_END && s.start_state.is_none() {
            return fail(n);
        }
        if s.is_decision() {
            if ntrans > 1 && s.decision < 0 {
                return fail(n);
            }
        } else if ntrans > 1 && s.kind != RULE_STOP {
            return fail(n);
        }
    }
    Ok(())
}

/// `inlineSetRules`: a call of a rule that only matches one atom, range or set becomes that
/// match. Kept as Java has it, including its slip: when the first inlined call is the i-th
/// transition, the i transitions before it are replaced by i copies of that call.
fn inline_set_rules(atn: &mut Atn) -> Result<usize, String> {
    let mut inlined = 0;
    let mut inline_of: Vec<Option<usize>> = vec![None; atn.rule_to_start.len()];
    for (rule, slot) in inline_of.iter_mut().enumerate() {
        let mut middle = atn.rule_to_start[rule];
        let mut steps = 0;
        loop {
            let s = &atn.states[middle];
            let opt = s.optimized_transitions();
            if s.epsilon_only
                && opt.len() == 1
                && atn.transitions[opt[0]].serialization_type() == 1
                && steps <= atn.states.len()
            {
                middle = atn.transitions[opt[0]].target;
                steps += 1;
            } else {
                break;
            }
        }
        let opt = atn.states[middle].optimized_transitions();
        if opt.len() != 1 {
            continue;
        }
        let m = &atn.transitions[opt[0]];
        let target = &atn.states[m.target];
        let topt = target.optimized_transitions();
        if m.is_epsilon()
            || !target.epsilon_only
            || topt.len() != 1
            || atn.states[atn.transitions[topt[0]].target].kind != RULE_STOP
        {
            continue;
        }
        if matches!(
            m.kind,
            TransitionKind::Atom(_) | TransitionKind::Range { .. } | TransitionKind::Set(_)
        ) {
            *slot = Some(opt[0]);
        }
    }

    let mut n = 0;
    while n < atn.states.len() {
        if atn.states[n].rule_index < 0 {
            n += 1;
            continue;
        }
        let current: Vec<usize> = atn.states[n].optimized_transitions().to_vec();
        let mut list: Option<Vec<usize>> = None;
        for (i, &tid) in current.iter().enumerate() {
            let t = &atn.transitions[tid];
            let effective = match t.kind {
                TransitionKind::Rule { follow, .. } => {
                    let rule = atn.states[t.target].rule_index as usize;
                    inline_of[rule].map(|e| (e, follow))
                }
                _ => None,
            };
            let Some((effective, follow)) = effective else {
                if let Some(l) = list.as_mut() {
                    l.push(tid);
                }
                continue;
            };
            let l = list.get_or_insert_with(|| vec![current[i]; i]);
            inlined += 1;
            let intermediate = atn.add_state(State::new(BASIC, atn.states[follow].rule_index));
            l.push(atn.new_transition(Transition::epsilon(intermediate)));
            let kind = match &atn.transitions[effective].kind {
                TransitionKind::Atom(a) => TransitionKind::Atom(*a),
                TransitionKind::Range { from, to } => TransitionKind::Range {
                    from: *from,
                    to: *to,
                },
                TransitionKind::Set(s) => TransitionKind::Set(s.clone()),
                _ => return Err("UnsupportedOperationException".to_owned()),
            };
            atn.add_transition(
                intermediate,
                Transition {
                    target: follow,
                    kind,
                },
            );
        }
        if let Some(l) = list {
            atn.set_optimized(n, l);
        }
        n += 1;
    }
    Ok(inlined)
}

fn plain_epsilon(t: &Transition) -> bool {
    matches!(
        t.kind,
        TransitionKind::Epsilon {
            outermost_precedence_return: -1
        }
    )
}

/// `combineChainedEpsilons`: an epsilon edge into a basic state that only has plain epsilon
/// edges is replaced by edges to that state's targets.
fn combine_chained_epsilons(atn: &mut Atn) -> usize {
    let mut removed = 0;
    for n in 0..atn.states.len() {
        let s = &atn.states[n];
        if !s.epsilon_only || s.kind == RULE_STOP {
            continue;
        }
        let current: Vec<usize> = s.optimized_transitions().to_vec();
        let mut list: Option<Vec<usize>> = None;
        for (i, &tid) in current.iter().enumerate() {
            let t = &atn.transitions[tid];
            let intermediate = &atn.states[t.target];
            let chain = plain_epsilon(t)
                && intermediate.kind == BASIC
                && intermediate.epsilon_only
                && atn.optimized_of(t.target).all(plain_epsilon);
            if !chain {
                if let Some(l) = list.as_mut() {
                    l.push(tid);
                }
                continue;
            }
            removed += 1;
            let targets: Vec<usize> = atn.optimized_of(t.target).map(|t| t.target).collect();
            let l = list.get_or_insert_with(|| current[..i].to_vec());
            for target in targets {
                l.push(atn.new_transition(Transition::epsilon(target)));
            }
        }
        if let Some(l) = list {
            atn.set_optimized(n, l);
        }
    }
    removed
}

/// `optimizeSets`: alternatives of a decision that each match one atom, range or set and go
/// straight to the block end become one set match. Not done for lexers (order matters there).
fn optimize_sets(atn: &mut Atn) -> usize {
    if atn.grammar_type == GrammarType::Lexer {
        return 0;
    }
    let mut removed = 0;
    for d in 0..atn.decision_to_state.len() {
        let decision = atn.decision_to_state[d];
        let current: Vec<usize> = atn.states[decision].optimized_transitions().to_vec();
        let mut set_alts = IntervalSet::default();
        for (i, &tid) in current.iter().enumerate() {
            let eps = &atn.transitions[tid];
            if eps.serialization_type() != 1 {
                continue;
            }
            let topt = atn.states[eps.target].optimized_transitions();
            if topt.len() != 1 {
                continue;
            }
            let t = &atn.transitions[topt[0]];
            if atn.states[t.target].kind != BLOCK_END {
                continue;
            }
            if matches!(
                t.kind,
                TransitionKind::Atom(_) | TransitionKind::Range { .. } | TransitionKind::Set(_)
            ) {
                set_alts.add(i as i32, i as i32);
            }
        }
        if set_alts.size() <= 1 {
            continue;
        }
        let mut list: Vec<usize> = current
            .iter()
            .enumerate()
            .filter(|(i, _)| !set_alts.contains(*i as i32))
            .map(|(_, &t)| t)
            .collect();
        let match_of = |atn: &Atn, i: usize| -> usize {
            atn.states[atn.transitions[current[i]].target].optimized_transitions()[0]
        };
        let min = set_alts.min_element().unwrap_or(0) as usize;
        let block_end = atn.transitions[match_of(atn, min)].target;
        let mut match_set = IntervalSet::default();
        for &(a, b) in &set_alts.intervals {
            for j in a..=b {
                if let Some(label) = atn.transitions[match_of(atn, j as usize)].label() {
                    match_set.add_all(&label);
                }
            }
        }
        let kind = if match_set.intervals.len() == 1 {
            let (a, b) = match_set.intervals[0];
            if match_set.size() == 1 {
                TransitionKind::Atom(a)
            } else {
                TransitionKind::Range { from: a, to: b }
            }
        } else {
            TransitionKind::Set(match_set)
        };
        let state = atn.add_state(State::new(BASIC, atn.states[decision].rule_index));
        atn.add_transition(
            state,
            Transition {
                target: block_end,
                kind,
            },
        );
        list.push(atn.new_transition(Transition::epsilon(state)));
        removed += current.len() - list.len();
        atn.set_optimized(decision, list);
    }
    removed
}

/// `identifyTailCalls`.
fn identify_tail_calls(atn: &mut Atn) {
    for n in 0..atn.states.len() {
        let mut ids: Vec<usize> = atn.states[n].transitions.clone();
        if let Some(opt) = &atn.states[n].optimized {
            ids.extend(opt);
        }
        for tid in ids {
            let TransitionKind::Rule { follow, .. } = atn.transitions[tid].kind else {
                continue;
            };
            let plain = tail_call(atn, tid, follow, false);
            let optimized = tail_call(atn, tid, follow, true);
            if let TransitionKind::Rule {
                tail_call,
                optimized_tail_call,
                ..
            } = &mut atn.transitions[tid].kind
            {
                *tail_call = plain;
                *optimized_tail_call = optimized;
            }
        }
    }
}

/// `testTailCall`: whether only plain epsilon edges lead from the follow state to rule stops.
/// Java never marks states as visited; this does, which gives the same answer wherever Java's
/// walk ends.
fn tail_call(atn: &Atn, tid: usize, follow: usize, optimized: bool) -> bool {
    if let TransitionKind::Rule {
        tail_call,
        optimized_tail_call,
        ..
    } = atn.transitions[tid].kind
        && ((!optimized && tail_call) || (optimized && optimized_tail_call))
    {
        return true;
    }
    let mut seen = vec![false; atn.states.len()];
    let mut work = VecDeque::from([follow]);
    while let Some(n) = work.pop_front() {
        if seen[n] {
            continue;
        }
        seen[n] = true;
        let s = &atn.states[n];
        if s.kind == RULE_STOP {
            continue;
        }
        if !s.epsilon_only {
            return false;
        }
        let list = if optimized {
            s.optimized_transitions()
        } else {
            &s.transitions
        };
        for &t in list {
            let t = &atn.transitions[t];
            if t.serialization_type() != 1 {
                return false;
            }
            work.push_back(t.target);
        }
    }
    true
}
