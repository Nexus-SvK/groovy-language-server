//! The fork's `ParserATNSimulator.adaptivePredict` (SLL, then full LL on conflicts in LL mode).
//!
//! Like the fork, SLL predictions go through a DFA cache shared by all parses on the thread
//! (start states per decision and precedence, edges per token, equal states shared); full-context
//! predictions are computed afresh (the fork's global-context DFA is off). The cache only
//! memoizes: `oracle/parse.sh` checks that Groovy gives the same results with a fresh cache per
//! file and with one shared across files.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::atn::TransitionKind;
use crate::atn::state_type::*;
use crate::interval::EOF;
use crate::lexer::LexError;
use crate::parser::{CtxId, Mode, PResult, Parser, RecErr, RecKind, Unwind};
use crate::pconfig::{Config, ConfigSet, Conflict};
use crate::pcontext::{EMPTY_FULL_STATE_KEY, Pc};
use crate::semantic::Sem;

/// A DFA state as `addDFAState` builds it.
#[derive(Debug, Clone)]
pub(crate) struct DState {
    configs: ConfigSet,
    accept: bool,
    prediction: u32,
    predicates: Option<Vec<(Sem, u32)>>,
    /// Its index in the cache (SLL states only).
    id: Option<usize>,
}

#[derive(Debug, Clone)]
struct SimState {
    outer: CtxId,
    s0: Rc<DState>,
    use_context: bool,
    remaining: Option<CtxId>,
}

/// The SLL DFA of every decision.
#[derive(Default)]
struct Dfa {
    states: Vec<Rc<DState>>,
    lookup: HashMap<(usize, u64), Vec<usize>>,
    /// (state, token) -> next state, `None` for the error state.
    edges: HashMap<(usize, i32), Option<usize>>,
    /// (decision, precedence or -1) -> start state.
    starts: HashMap<(usize, i32), usize>,
}

/// More states than this and the cache starts over (Groovy clears its parser DFA every 64
/// parses).
const MAX_STATES: usize = 200_000;

thread_local! {
    static DFA: RefCell<Dfa> = RefCell::new(Dfa::default());
}

fn configs_hash(c: &ConfigSet) -> u64 {
    let mut h = DefaultHasher::new();
    c.outermost.hash(&mut h);
    for x in &c.configs {
        x.hash(&mut h);
    }
    h.finish()
}

/// The cached state equal to `d` in `decision`'s DFA, adding it if there is none.
fn intern(decision: usize, mut d: DState) -> Rc<DState> {
    DFA.with(|cell| {
        let mut dfa = cell.borrow_mut();
        if dfa.states.len() > MAX_STATES {
            *dfa = Dfa::default();
        }
        let key = (decision, configs_hash(&d.configs));
        if let Some(ids) = dfa.lookup.get(&key) {
            for &id in ids {
                let e = &dfa.states[id];
                if e.configs.outermost == d.configs.outermost
                    && e.configs.configs == d.configs.configs
                {
                    return e.clone();
                }
            }
        }
        let id = dfa.states.len();
        d.id = Some(id);
        let rc = Rc::new(d);
        dfa.states.push(rc.clone());
        dfa.lookup.entry(key).or_default().push(id);
        rc
    })
}

fn cached_start(key: (usize, i32)) -> Option<Rc<DState>> {
    DFA.with(|cell| {
        let dfa = cell.borrow();
        dfa.starts.get(&key).map(|&id| dfa.states[id].clone())
    })
}

fn set_start(key: (usize, i32), s: &DState) {
    if let Some(id) = s.id {
        DFA.with(|cell| cell.borrow_mut().starts.insert(key, id));
    }
}

/// The cached edge from `s` on `t`: `Some(None)` is the error state.
fn cached_edge(s: &DState, t: i32) -> Option<Option<Rc<DState>>> {
    let id = s.id?;
    DFA.with(|cell| {
        let dfa = cell.borrow();
        dfa.edges
            .get(&(id, t))
            .map(|e| e.map(|n| dfa.states[n].clone()))
    })
}

fn set_edge(s: &DState, t: i32, target: Option<&DState>) {
    if let Some(id) = s.id {
        let to = target.and_then(|d| d.id);
        if target.is_none() || to.is_some() {
            DFA.with(|cell| cell.borrow_mut().edges.insert((id, t), to));
        }
    }
}

fn class_cast() -> Unwind {
    Unwind::Fatal(LexError::Other("ClassCastException".to_owned()))
}

impl Parser<'_> {
    fn is_precedence_dfa(&self, decision: usize) -> bool {
        let s = &self.atn.states[self.atn.decision_to_state[decision]];
        s.kind == STAR_LOOP_ENTRY && s.precedence_rule_decision
    }

    /// `getReturnState(RuleContext)`.
    fn return_state(&self, c: CtxId) -> PResult<i32> {
        if self.ctx_is_empty(c) {
            return Ok(EMPTY_FULL_STATE_KEY);
        }
        let s = self.ctxs[c].invoking_state as usize;
        let t = self
            .atn
            .states
            .get(s)
            .and_then(|st| st.transitions.first())
            .map(|&t| &self.atn.transitions[t]);
        match t.map(|t| &t.kind) {
            Some(TransitionKind::Rule { follow, .. }) => Ok(*follow as i32),
            _ => Err(class_cast()),
        }
    }

    /// `skipTailCalls`.
    fn skip_tail_calls(&self, mut c: CtxId) -> PResult<CtxId> {
        while !self.ctx_is_empty(c) {
            let s = self.ctxs[c].invoking_state as usize;
            let t = self
                .atn
                .states
                .get(s)
                .and_then(|st| st.transitions.first())
                .map(|&t| &self.atn.transitions[t]);
            match t.map(|t| &t.kind) {
                Some(TransitionKind::Rule { tail_call, .. }) => {
                    if !tail_call {
                        break;
                    }
                }
                _ => return Err(class_cast()),
            }
            match self.ctx_parent(c) {
                Some(p) => c = p,
                None => break,
            }
        }
        Ok(c)
    }

    /// `adaptivePredict(input, decision, outerContext, useContext)`.
    pub(crate) fn adaptive_predict(
        &mut self,
        decision: usize,
        outer: CtxId,
        use_context: bool,
    ) -> PResult<u32> {
        let dstate = &self.atn.states[self.atn.decision_to_state[decision]];
        self.user_wants_ctx = use_context || (self.mode != Mode::Sll && !dstate.sll);
        let saved = self.cur_decision.replace(decision);
        let index = self.tokens.index();
        let result = self
            .compute_start_state(decision, outer, use_context)
            .and_then(|state| self.exec_dfa(decision, index, state));
        self.cur_decision = saved;
        let seek = self.tokens.seek(index);
        match (result, seek) {
            (Ok(alt), Ok(())) => Ok(alt),
            (Ok(_), Err(e)) => Err(e.into()),
            (Err(e), _) => Err(e),
        }
    }

    fn exec_dfa(&mut self, decision: usize, start: isize, state: SimState) -> PResult<u32> {
        let outer = state.outer;
        let mut s = state.s0.clone();
        let mut t = self.tokens.la(1)?;
        while !s.accept {
            let edge = if state.use_context {
                None
            } else {
                cached_edge(&s, t)
            };
            let here = SimState {
                outer,
                s0: s.clone(),
                use_context: state.use_context,
                remaining: state.remaining,
            };
            match edge {
                None => return self.exec_atn(decision, start, here),
                Some(None) => return self.handle_no_viable_alt(start, &here),
                Some(Some(next)) => {
                    s = next;
                    if !s.accept && t != EOF {
                        self.tokens.consume()?;
                        t = self.tokens.la(1)?;
                    }
                }
            }
        }
        let s = &s;
        if !state.use_context
            && s.configs.conflict.is_some()
            && self.user_wants_ctx
            && (s.configs.dips || !s.configs.is_exact_conflict())
        {
            if let Some(preds) = s.predicates.clone() {
                let conflict_index = self.tokens.index();
                if conflict_index != start {
                    self.tokens.seek(start)?;
                }
                let alts = self.eval_semantic(&preds, outer, true)?;
                if alts.len() == 1 {
                    return Ok(alts[0]);
                }
                if conflict_index != start {
                    self.tokens.seek(conflict_index)?;
                }
            }
            self.tokens.seek(start)?;
            return self.adaptive_predict(decision, outer, true);
        }
        if let Some(preds) = s.predicates.clone() {
            let stop = self.tokens.index();
            if start != stop {
                self.tokens.seek(start)?;
            }
            let alts = self.eval_semantic(&preds, outer, false)?;
            return match alts.len() {
                0 => Err(self.no_viable_alt(outer, start)?),
                1 => Ok(alts[0]),
                _ => {
                    if start != stop {
                        self.tokens.seek(stop)?;
                    }
                    Ok(alts[0])
                }
            };
        }
        Ok(s.prediction)
    }

    fn no_viable_alt(&mut self, outer: CtxId, start: isize) -> PResult<Unwind> {
        let offending = self.tokens.lt(1)?;
        Ok(Unwind::Recog(RecErr {
            kind: RecKind::NoViableAlt {
                start: start.max(0) as usize,
            },
            offending: Some(offending),
            state: self.state,
            ctx: Some(outer),
        }))
    }

    fn exec_atn(&mut self, decision: usize, start: isize, initial: SimState) -> PResult<u32> {
        let outer = initial.outer;
        let use_context = initial.use_context;
        let mut t = self.tokens.la(1)?;
        let mut previous = initial;
        loop {
            let Some(next) = self.compute_reach_set(decision, &previous, t)? else {
                return self.handle_no_viable_alt(start, &previous);
            };
            let d = &next.s0;
            if d.accept {
                let mut conflicting: Option<Vec<u32>> =
                    d.configs.conflicting_alts().map(<[u32]>::to_vec);
                let mut predicted = d.prediction;
                let mut attempt_full = conflicting.is_some() && self.user_wants_ctx;
                if attempt_full {
                    attempt_full =
                        !use_context && (d.configs.dips || !d.configs.is_exact_conflict());
                }
                if d.configs.has_semantic
                    && let Some(preds) = d.predicates.clone()
                {
                    let conflict_index = self.tokens.index();
                    if conflict_index != start {
                        self.tokens.seek(start)?;
                    }
                    let alts = self.eval_semantic(&preds, outer, attempt_full)?;
                    match alts.len() {
                        0 => return Err(self.no_viable_alt(outer, start)?),
                        1 => return Ok(alts[0]),
                        _ => {}
                    }
                    conflicting = Some(alts);
                    if conflict_index != start {
                        self.tokens.seek(conflict_index)?;
                    }
                }
                if !attempt_full {
                    if let Some(c) = conflicting {
                        predicted = c[0];
                    }
                    return Ok(predicted);
                }
                let full = self.compute_start_state(decision, outer, true)?;
                self.tokens.seek(start)?;
                return self.exec_atn(decision, start, full);
            }
            previous = next;
            if t != EOF {
                self.tokens.consume()?;
                t = self.tokens.la(1)?;
            }
        }
    }

    fn handle_no_viable_alt(&mut self, start: isize, previous: &SimState) -> PResult<u32> {
        let configs = &previous.s0.configs;
        let mut alts: Vec<u32> = Vec::new();
        let mut max_alt = 0;
        for c in &configs.configs {
            if c.reaches() || self.atn.states[c.state].kind == RULE_STOP {
                alts.push(c.alt);
                max_alt = max_alt.max(c.alt);
            }
        }
        alts.sort_unstable();
        alts.dedup();
        match alts.len() {
            0 => {}
            1 => return Ok(alts[0]),
            _ => {
                if !configs.has_semantic {
                    return Ok(alts[0]);
                }
                let mut filtered = ConfigSet::new();
                for c in &configs.configs {
                    if c.reaches() || self.atn.states[c.state].kind == RULE_STOP {
                        filtered.add(c.clone());
                    }
                }
                if let Some(a2p) = preds_for_ambig_alts(&alts, &filtered, max_alt as usize)
                    && let Some(preds) = predicate_predictions(&alts, &a2p)
                {
                    let stop = self.tokens.index();
                    self.tokens.seek(start)?;
                    let r = self.eval_semantic(&preds, previous.outer, false);
                    self.tokens.seek(stop)?;
                    let filtered_alts = r?;
                    if let Some(&a) = filtered_alts.first() {
                        return Ok(a);
                    }
                }
                return Ok(alts[0]);
            }
        }
        Err(self.no_viable_alt(previous.outer, start)?)
    }

    fn compute_reach_set(
        &mut self,
        decision: usize,
        previous: &SimState,
        t: i32,
    ) -> PResult<Option<SimState>> {
        let s = &previous.s0;
        if s.accept {
            return Ok(Some(previous.clone()));
        }
        let (target, remaining) =
            self.compute_target_state(decision, s, previous.remaining, t, previous.use_context)?;
        if !previous.use_context {
            set_edge(s, t, target.as_deref());
        }
        Ok(target.map(|s0| SimState {
            outer: previous.outer,
            s0,
            use_context: previous.use_context,
            remaining,
        }))
    }

    fn matches(&self, kind: &TransitionKind, t: i32, max: i32) -> bool {
        match kind {
            TransitionKind::Atom(l) => *l == t,
            TransitionKind::Range { from, to } => *from <= t && t <= *to,
            TransitionKind::Set(s) => s.contains(t),
            TransitionKind::NotSet(s) => t >= 0 && t <= max && !s.contains(t),
            TransitionKind::Wildcard => t >= 0 && t <= max,
            _ => false,
        }
    }

    fn compute_target_state(
        &mut self,
        decision: usize,
        s: &DState,
        mut remaining: Option<CtxId>,
        t: i32,
        use_context: bool,
    ) -> PResult<(Option<Rc<DState>>, Option<CtxId>)> {
        let mut closure_configs: Vec<Config> = s.configs.configs.clone();
        let mut reach = ConfigSet::new();
        let max = self.atn.max_token_type;
        loop {
            let has_more = !use_context || remaining.is_some();
            if !has_more {
                reach.outermost = true;
            }
            let mut intermediate = ConfigSet::new();
            let mut skipped: Option<Vec<Config>> = None;
            for c in &closure_configs {
                let st = &self.atn.states[c.state];
                if st.kind == RULE_STOP {
                    if (use_context && !c.reaches()) || t == EOF {
                        skipped.get_or_insert_with(Vec::new).push(c.clone());
                    }
                    continue;
                }
                for &tid in st.optimized_transitions() {
                    let tr = &self.atn.transitions[tid];
                    if self.matches(&tr.kind, t, max) {
                        intermediate.add(c.to(tr.target));
                    }
                }
            }
            if skipped.is_none() && t != EOF && intermediate.unique_alt != 0 {
                intermediate.outermost = reach.outermost;
                reach = intermediate;
                break;
            }
            self.closure_set(&intermediate.configs, &mut reach, false, has_more, t == EOF);
            let step_into_global = reach.dips;
            if t == EOF {
                reach = self.remove_all_not_in_rule_stop(reach);
            }
            if let Some(sk) = skipped
                && (!use_context || !self.has_config_in_rule_stop(&reach))
            {
                for c in sk {
                    reach.add(c);
                }
            }
            if use_context && step_into_global {
                reach.clear();
                let Some(rem) = remaining else {
                    break;
                };
                let rem = self.skip_tail_calls(rem)?;
                let next = self.return_state(rem)?;
                remaining = if self.ctx_is_empty(rem) {
                    None
                } else {
                    self.ctx_parent(rem)
                };
                if next != EMPTY_FULL_STATE_KEY {
                    closure_configs = closure_configs
                        .iter()
                        .map(|c| {
                            let ctx = c.ctx.append_context_state(next);
                            c.to_ctx(c.state, ctx)
                        })
                        .collect();
                }
                continue;
            }
            break;
        }
        if reach.is_empty() {
            return Ok((None, remaining));
        }
        let d = self.add_dfa_state(decision, reach);
        let d = if use_context {
            Rc::new(d)
        } else {
            intern(decision, d)
        };
        Ok((Some(d), remaining))
    }

    fn has_config_in_rule_stop(&self, configs: &ConfigSet) -> bool {
        configs
            .configs
            .iter()
            .any(|c| self.atn.states[c.state].kind == RULE_STOP)
    }

    fn remove_all_not_in_rule_stop(&self, configs: ConfigSet) -> ConfigSet {
        if configs
            .configs
            .iter()
            .all(|c| self.atn.states[c.state].kind == RULE_STOP)
        {
            return configs;
        }
        let mut out = ConfigSet::new();
        for c in configs.configs {
            if self.atn.states[c.state].kind == RULE_STOP {
                out.add(c);
            }
        }
        out
    }

    fn compute_start_state(
        &mut self,
        decision: usize,
        global: CtxId,
        use_context: bool,
    ) -> PResult<SimState> {
        let precedence_dfa = self.is_precedence_dfa(decision);
        let key = (
            decision,
            if precedence_dfa {
                *self.precedence.last().unwrap_or(&0)
            } else {
                -1
            },
        );
        if !use_context && let Some(s0) = cached_start(key) {
            return Ok(SimState {
                outer: global,
                s0,
                use_context,
                remaining: Some(global),
            });
        }
        let p = self.atn.decision_to_state[decision];
        let mut remaining = Some(global);
        let mut initial = if use_context {
            Pc::empty_full()
        } else {
            Pc::empty_local()
        };
        if use_context {
            while let Some(r) = remaining {
                if self.ctx_is_empty(r) {
                    remaining = None;
                } else {
                    let ret = self.return_state(r)?;
                    initial = initial.append_context_state(ret);
                    remaining = self.ctx_parent(r);
                }
            }
        }
        let mut configs = ConfigSet::new();
        let source: Vec<Config> = self.atn.states[p]
            .transitions
            .iter()
            .enumerate()
            .map(|(i, &tid)| {
                Config::create(
                    self.atn.transitions[tid].target,
                    i as u32 + 1,
                    initial.clone(),
                    Sem::None,
                )
            })
            .collect();
        let mut intermediate = ConfigSet::new();
        for c in source {
            intermediate.add(c);
        }
        let has_more = remaining.is_some();
        if !has_more {
            configs.outermost = true;
        }
        self.closure_set(&intermediate.configs, &mut configs, true, has_more, false);
        if !use_context && precedence_dfa {
            configs = self.apply_precedence_filter(configs);
        }
        let s0 = self.add_dfa_state(decision, configs);
        let s0 = if use_context {
            Rc::new(s0)
        } else {
            let s0 = intern(decision, s0);
            set_start(key, &s0);
            s0
        };
        Ok(SimState {
            outer: global,
            s0,
            use_context,
            remaining,
        })
    }

    fn apply_precedence_filter(&self, configs: ConfigSet) -> ConfigSet {
        let prec = |p: i32| self.precpred(p);
        let mut from_alt1: HashMap<usize, Pc> = HashMap::new();
        let mut out = ConfigSet::new();
        for c in &configs.configs {
            if c.alt != 1 {
                continue;
            }
            let Some(updated) = c.sem.eval_precedence(&prec) else {
                continue;
            };
            from_alt1.insert(c.state, c.ctx.clone());
            if updated != c.sem {
                out.add(c.to_sem(c.state, updated));
            } else {
                out.add(c.clone());
            }
        }
        for c in &configs.configs {
            if c.alt == 1 {
                continue;
            }
            if !c.suppress && from_alt1.get(&c.state).is_some_and(|ctx| *ctx == c.ctx) {
                continue;
            }
            out.add(c.clone());
        }
        out
    }

    fn closure_set(
        &self,
        source: &[Config],
        configs: &mut ConfigSet,
        collect: bool,
        has_more: bool,
        treat_eof: bool,
    ) {
        let mut current: Vec<Config> = source.to_vec();
        let mut busy: HashSet<Config> = HashSet::new();
        while !current.is_empty() {
            let mut intermediate = ConfigSet::new();
            for c in current {
                self.closure(
                    c,
                    configs,
                    &mut intermediate,
                    &mut busy,
                    collect,
                    has_more,
                    0,
                    treat_eof,
                );
            }
            current = intermediate.configs;
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a port of ParserATNSimulator.closure"
    )]
    fn closure(
        &self,
        config: Config,
        configs: &mut ConfigSet,
        intermediate: &mut ConfigSet,
        busy: &mut HashSet<Config>,
        collect: bool,
        has_more: bool,
        depth: i32,
        treat_eof: bool,
    ) {
        let ctx = config.ctx.clone();
        let mut config = config;
        let p = config.state;
        if self.atn.states[p].kind == RULE_STOP {
            if !ctx.is_empty() {
                let has_empty = ctx.has_empty();
                let non_empty = ctx.size() - usize::from(has_empty);
                for i in 0..non_empty {
                    let mut c = Config::create(
                        ctx.return_state(i) as usize,
                        config.alt,
                        ctx.parent(i),
                        config.sem.clone(),
                    );
                    c.depth = config.depth;
                    c.suppress = config.suppress;
                    self.closure(
                        c,
                        configs,
                        intermediate,
                        busy,
                        collect,
                        has_more,
                        depth - 1,
                        treat_eof,
                    );
                }
                if !has_empty || !has_more {
                    return;
                }
                config = config.to_ctx(p, Pc::empty_local());
            } else if !has_more {
                configs.add(config);
                return;
            } else if !ctx.is_empty_local() {
                config = config.to_ctx(p, Pc::empty_local());
            } else if !config.reaches() {
                configs.add(config.clone());
            }
        }
        let st = &self.atn.states[p];
        if !st.epsilon_only {
            configs.add(config.clone());
        }
        let precedence_dfa = self.cur_decision.is_some_and(|d| self.is_precedence_dfa(d));
        let dfa_rule = self
            .cur_decision
            .map(|d| self.atn.states[self.atn.decision_to_state[d]].rule_index);
        for (i, &tid) in st.optimized_transitions().iter().enumerate() {
            if i == 0
                && st.kind == STAR_LOOP_ENTRY
                && st.precedence_rule_decision
                && !ctx.has_empty()
            {
                let loopbacks = st.precedence_loopbacks.as_deref().unwrap_or(&[]);
                let suppress = (0..ctx.size()).all(|j| {
                    loopbacks
                        .binary_search(&(ctx.return_state(j) as usize))
                        .is_ok()
                });
                if suppress {
                    continue;
                }
            }
            let t = &self.atn.transitions[tid];
            let continue_collecting = !matches!(t.kind, TransitionKind::Action { .. }) && collect;
            let Some(mut c) =
                self.epsilon_target(&config, tid, continue_collecting, depth == 0, treat_eof)
            else {
                continue;
            };
            let is_rule = matches!(t.kind, TransitionKind::Rule { .. });
            if is_rule && !collect {
                intermediate.add(c);
                continue;
            }
            let mut new_depth = depth;
            if st.kind == RULE_STOP {
                if precedence_dfa
                    && let TransitionKind::Epsilon {
                        outermost_precedence_return,
                    } = t.kind
                    && Some(outermost_precedence_return) == dfa_rule
                {
                    c.suppress = true;
                }
                c.set_depth(i32::from(c.depth) + 1);
                if !busy.insert(c.clone()) {
                    continue;
                }
                new_depth -= 1;
            } else if let TransitionKind::Rule {
                optimized_tail_call,
                ..
            } = t.kind
            {
                if optimized_tail_call && !ctx.is_empty_local() {
                    if new_depth == 0 {
                        new_depth -= 1;
                    }
                } else if new_depth >= 0 {
                    new_depth += 1;
                }
            } else if !t.is_epsilon() && !busy.insert(c.clone()) {
                continue;
            }
            self.closure(
                c,
                configs,
                intermediate,
                busy,
                continue_collecting,
                has_more,
                new_depth,
                treat_eof,
            );
        }
    }

    fn epsilon_target(
        &self,
        config: &Config,
        tid: usize,
        collect: bool,
        in_context: bool,
        treat_eof: bool,
    ) -> Option<Config> {
        let t = &self.atn.transitions[tid];
        match &t.kind {
            TransitionKind::Rule {
                follow,
                optimized_tail_call,
                ..
            } => {
                let ctx = if *optimized_tail_call && !config.ctx.is_empty_local() {
                    config.ctx.clone()
                } else {
                    config.ctx.get_child(*follow as i32)
                };
                Some(config.to_ctx(t.target, ctx))
            }
            TransitionKind::Precedence(p) => {
                if collect && in_context {
                    Some(config.to_sem(t.target, Sem::and(&config.sem, &Sem::Prec(*p))))
                } else {
                    Some(config.to(t.target))
                }
            }
            TransitionKind::Predicate {
                rule_index,
                pred_index,
                ctx_dependent,
            } => {
                if collect && (!ctx_dependent || in_context) {
                    let pred = Sem::Pred {
                        rule: *rule_index,
                        pred: *pred_index,
                        ctx_dependent: *ctx_dependent,
                    };
                    Some(config.to_sem(t.target, Sem::and(&config.sem, &pred)))
                } else {
                    Some(config.to(t.target))
                }
            }
            TransitionKind::Action { .. } | TransitionKind::Epsilon { .. } => {
                Some(config.to(t.target))
            }
            TransitionKind::Atom(_) | TransitionKind::Range { .. } | TransitionKind::Set(_) => {
                (treat_eof && self.matches(&t.kind, EOF, 1)).then(|| config.to(t.target))
            }
            _ => None,
        }
    }

    /// `addDFAState`.
    fn add_dfa_state(&self, decision: usize, mut configs: ConfigSet) -> DState {
        if configs.conflict.is_none() {
            configs.conflict = self.is_conflicted(&configs);
        }
        let unique = unique_alt(&configs.configs);
        let (accept, prediction) = if unique != 0 {
            (true, unique)
        } else if let Some(c) = &configs.conflict {
            (true, c.alts[0])
        } else {
            (false, 0)
        };
        let mut predicates = None;
        if accept && configs.has_semantic {
            let nalts = self.atn.states[self.atn.decision_to_state[decision]]
                .transitions
                .len();
            let conflicting: Vec<u32> = match &configs.conflict {
                Some(c) => c.alts.clone(),
                None if configs.unique_alt != 0 => vec![configs.unique_alt],
                None => Vec::new(),
            };
            if let Some(a2p) = preds_for_ambig_alts(&conflicting, &configs, nalts) {
                predicates = predicate_predictions(&conflicting, &a2p);
            }
        }
        DState {
            configs,
            accept,
            prediction,
            predicates,
            id: None,
        }
    }

    fn eval_semantic(
        &mut self,
        preds: &[(Sem, u32)],
        outer: CtxId,
        complete: bool,
    ) -> PResult<Vec<u32>> {
        let mut out = Vec::new();
        for (pred, alt) in preds {
            if *pred == Sem::None {
                out.push(*alt);
                if !complete {
                    break;
                }
                continue;
            }
            let precedence = *self.precedence.last().unwrap_or(&0);
            let mut sempred = |_rule: i32, p: i32, ctx_dep: bool| -> PResult<bool> {
                if p < 0 {
                    return Ok(true);
                }
                self.sempred(ctx_dep.then_some(outer), p)
            };
            let ok = pred.eval(&mut sempred, &|p| p >= precedence)?;
            if ok {
                out.push(*alt);
                if !complete {
                    break;
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }

    /// `isConflicted`.
    fn is_conflicted(&self, set: &ConfigSet) -> Option<Conflict> {
        if set.unique_alt != 0 || set.len() <= 1 {
            return None;
        }
        let nss = |c: &Config| -> i64 {
            if self.atn.states[c.state].kind == RULE_STOP {
                -1
            } else {
                c.state as i64
            }
        };
        let mut configs: Vec<&Config> = set.configs.iter().collect();
        configs.sort_by(|a, b| nss(a).cmp(&nss(b)).then(a.alt.cmp(&b.alt)));
        let mut exact = !set.dips;
        let mut alts: Vec<u32> = Vec::new();
        let first = configs[0];
        let min_alt = first.alt;
        alts.push(min_alt);
        let mut current = nss(first);
        for c in &configs {
            let s = nss(c);
            if s != current {
                if c.alt != min_alt {
                    return None;
                }
                current = s;
            }
        }
        if exact {
            current = nss(first);
            let mut represented: Vec<u32> = Vec::new();
            let mut max_alt = min_alt;
            for c in &configs {
                if nss(c) != current {
                    break;
                }
                represented.push(c.alt);
                max_alt = c.alt;
            }
            represented.sort_unstable();
            represented.dedup();
            current = nss(first);
            let mut current_alt = min_alt;
            for c in &configs {
                let s = nss(c);
                if s != current {
                    if current_alt != max_alt {
                        exact = false;
                        break;
                    }
                    current = s;
                    current_alt = min_alt;
                } else if c.alt != current_alt {
                    let next = represented.iter().copied().find(|&a| a > current_alt);
                    if Some(c.alt) != next {
                        exact = false;
                        break;
                    }
                    current_alt = c.alt;
                }
            }
        }
        current = nss(first);
        let mut last_min = 0;
        let mut joined = first.ctx.clone();
        let n = configs.len();
        for (i, c) in configs.iter().enumerate().skip(1) {
            if c.alt != min_alt || nss(c) != current {
                break;
            }
            last_min = i;
            joined = Pc::join(&joined, &c.ctx);
        }
        let mut i = last_min + 1;
        while i < n {
            let c = configs[i];
            alts.push(c.alt);
            if nss(c) != current {
                current = nss(c);
                last_min = i;
                joined = c.ctx.clone();
                for (j, c2) in configs.iter().enumerate().skip(i + 1) {
                    if c2.alt != min_alt || nss(c2) != current {
                        break;
                    }
                    last_min = j;
                    joined = Pc::join(&joined, &c2.ctx);
                }
                i = last_min + 1;
                continue;
            }
            let mut joined2 = c.ctx.clone();
            let current_alt = c.alt;
            let mut last = i;
            for (j, c2) in configs.iter().enumerate().skip(i + 1) {
                if c2.alt != current_alt || nss(c2) != current {
                    break;
                }
                last = j;
                joined2 = Pc::join(&joined2, &c2.ctx);
            }
            i = last + 1;
            let check = Pc::join(&joined, &joined2);
            if joined != check {
                return None;
            }
            exact = exact && joined == joined2;
        }
        alts.sort_unstable();
        alts.dedup();
        Some(Conflict { alts, exact })
    }
}

fn unique_alt(configs: &[Config]) -> u32 {
    let mut alt = 0;
    for c in configs {
        if alt == 0 {
            alt = c.alt;
        } else if c.alt != alt {
            return 0;
        }
    }
    alt
}

/// `getPredsForAmbigAlts`: per alternative, the OR of its configs' predicates.
fn preds_for_ambig_alts(ambig: &[u32], configs: &ConfigSet, nalts: usize) -> Option<Vec<Sem>> {
    let mut a2p: Vec<Option<Sem>> = vec![None; nalts + 1];
    for c in &configs.configs {
        if ambig.contains(&c.alt)
            && let Some(slot) = a2p.get_mut(c.alt as usize)
        {
            *slot = Some(Sem::or(slot.as_ref(), &c.sem));
        }
    }
    let mut n = 0;
    let out: Vec<Sem> = a2p
        .into_iter()
        .map(|p| match p {
            None => Sem::None,
            Some(p) => {
                if p != Sem::None {
                    n += 1;
                }
                p
            }
        })
        .collect();
    (n > 0).then_some(out)
}

/// `getPredicatePredictions`.
fn predicate_predictions(ambig: &[u32], a2p: &[Sem]) -> Option<Vec<(Sem, u32)>> {
    let mut pairs = Vec::new();
    let mut contains = false;
    for (i, pred) in a2p.iter().enumerate().skip(1) {
        let alt = i as u32;
        if ambig.contains(&alt) && *pred == Sem::None {
            pairs.push((pred.clone(), alt));
        } else if *pred != Sem::None {
            contains = true;
            pairs.push((pred.clone(), alt));
        }
    }
    contains.then_some(pairs)
}
