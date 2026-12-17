//! The ATN as the ANTLR fork Groovy bundles (`me.sunlan:antlr4-runtime` 4.13.2.6, shaded as
//! `groovyjarjarantlr4`) holds it after deserialization.
//!
//! States and transitions live in arenas. A transition's index is its identity: Java shares
//! transition objects between a state's `transitions` and its `optimizedTransitions`, and the
//! optimizer can list one object several times.

use crate::interval::IntervalSet;

/// `ATNState.getStateType()` values.
pub mod state_type {
    pub const INVALID: u8 = 0;
    pub const BASIC: u8 = 1;
    pub const RULE_START: u8 = 2;
    pub const BLOCK_START: u8 = 3;
    pub const PLUS_BLOCK_START: u8 = 4;
    pub const STAR_BLOCK_START: u8 = 5;
    pub const TOKEN_START: u8 = 6;
    pub const RULE_STOP: u8 = 7;
    pub const BLOCK_END: u8 = 8;
    pub const STAR_LOOP_BACK: u8 = 9;
    pub const STAR_LOOP_ENTRY: u8 = 10;
    pub const PLUS_LOOP_BACK: u8 = 11;
    pub const LOOP_END: u8 = 12;
}

use state_type::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrammarType {
    Lexer = 0,
    Parser = 1,
}

#[derive(Debug, Clone)]
pub struct State {
    pub number: usize,
    pub kind: u8,
    pub rule_index: i32,
    /// `epsilonOnlyTransitions`: set by the first `addTransition`, cleared by a mixed one.
    pub epsilon_only: bool,
    pub transitions: Vec<usize>,
    /// `optimizedTransitions` when it is not the same list as `transitions` (`isOptimized()`).
    pub optimized: Option<Vec<usize>>,
    // DecisionState
    pub decision: i32,
    pub non_greedy: bool,
    pub sll: bool,
    /// BlockStartState.endState
    pub end_state: Option<usize>,
    /// BlockEndState.startState
    pub start_state: Option<usize>,
    /// LoopEndState / PlusBlockStartState / StarLoopEntryState `loopBackState`.
    pub loop_back: Option<usize>,
    // StarLoopEntryState
    pub precedence_rule_decision: bool,
    pub precedence_loopbacks: Option<Vec<usize>>,
    // RuleStartState
    pub stop_state: Option<usize>,
    pub is_precedence_rule: bool,
    pub left_factored: bool,
}

impl State {
    pub fn new(kind: u8, rule_index: i32) -> Self {
        State {
            number: 0,
            kind,
            rule_index,
            epsilon_only: false,
            transitions: Vec::new(),
            optimized: None,
            decision: -1,
            non_greedy: false,
            sll: false,
            end_state: None,
            start_state: None,
            loop_back: None,
            precedence_rule_decision: false,
            precedence_loopbacks: None,
            stop_state: None,
            is_precedence_rule: false,
            left_factored: false,
        }
    }

    pub fn is_decision(&self) -> bool {
        matches!(
            self.kind,
            BLOCK_START
                | PLUS_BLOCK_START
                | STAR_BLOCK_START
                | TOKEN_START
                | STAR_LOOP_ENTRY
                | PLUS_LOOP_BACK
        )
    }

    pub fn is_block_start(&self) -> bool {
        matches!(self.kind, BLOCK_START | PLUS_BLOCK_START | STAR_BLOCK_START)
    }

    /// `optimizedTransitions` (the plain list when the state is not optimized).
    pub fn optimized_transitions(&self) -> &[usize] {
        self.optimized.as_deref().unwrap_or(&self.transitions)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransitionKind {
    Epsilon {
        outermost_precedence_return: i32,
    },
    Range {
        from: i32,
        to: i32,
    },
    Rule {
        rule_index: i32,
        precedence: i32,
        follow: usize,
        tail_call: bool,
        optimized_tail_call: bool,
    },
    Predicate {
        rule_index: i32,
        pred_index: i32,
        ctx_dependent: bool,
    },
    Atom(i32),
    Action {
        rule_index: i32,
        action_index: i32,
        ctx_dependent: bool,
    },
    Set(IntervalSet),
    NotSet(IntervalSet),
    Wildcard,
    Precedence(i32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub target: usize,
    pub kind: TransitionKind,
}

impl Transition {
    pub fn epsilon(target: usize) -> Self {
        Transition {
            target,
            kind: TransitionKind::Epsilon {
                outermost_precedence_return: -1,
            },
        }
    }

    /// `getSerializationType()`.
    pub fn serialization_type(&self) -> u8 {
        match self.kind {
            TransitionKind::Epsilon { .. } => 1,
            TransitionKind::Range { .. } => 2,
            TransitionKind::Rule { .. } => 3,
            TransitionKind::Predicate { .. } => 4,
            TransitionKind::Atom(_) => 5,
            TransitionKind::Action { .. } => 6,
            TransitionKind::Set(_) => 7,
            TransitionKind::NotSet(_) => 8,
            TransitionKind::Wildcard => 9,
            TransitionKind::Precedence(_) => 10,
        }
    }

    pub fn is_epsilon(&self) -> bool {
        matches!(
            self.kind,
            TransitionKind::Epsilon { .. }
                | TransitionKind::Rule { .. }
                | TransitionKind::Predicate { .. }
                | TransitionKind::Action { .. }
                | TransitionKind::Precedence(_)
        )
    }

    /// `label()`: the symbols an atom, range or set matches.
    pub fn label(&self) -> Option<IntervalSet> {
        match &self.kind {
            TransitionKind::Atom(l) => Some(IntervalSet::of(*l, *l)),
            TransitionKind::Range { from, to } => Some(IntervalSet::of(*from, *to)),
            TransitionKind::Set(s) | TransitionKind::NotSet(s) => Some(s.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexerAction {
    Channel(i32),
    Custom { rule_index: i32, action_index: i32 },
    Mode(i32),
    More,
    PopMode,
    PushMode(i32),
    Skip,
    Type(i32),
}

impl LexerAction {
    /// `LexerActionType.ordinal()`.
    pub fn ordinal(&self) -> u8 {
        match self {
            LexerAction::Channel(_) => 0,
            LexerAction::Custom { .. } => 1,
            LexerAction::Mode(_) => 2,
            LexerAction::More => 3,
            LexerAction::PopMode => 4,
            LexerAction::PushMode(_) => 5,
            LexerAction::Skip => 6,
            LexerAction::Type(_) => 7,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Atn {
    pub grammar_type: GrammarType,
    pub max_token_type: i32,
    pub states: Vec<State>,
    pub transitions: Vec<Transition>,
    pub rule_to_start: Vec<usize>,
    pub rule_to_stop: Vec<usize>,
    /// Lexer only.
    pub rule_to_token_type: Option<Vec<i32>>,
    pub mode_to_start: Vec<usize>,
    pub decision_to_state: Vec<usize>,
    pub lexer_actions: Vec<LexerAction>,
    pub has_unicode_smp: bool,
}

impl Atn {
    /// `ATN.addState`.
    pub fn add_state(&mut self, mut s: State) -> usize {
        let n = self.states.len();
        s.number = n;
        self.states.push(s);
        n
    }

    fn push_transition(&mut self, t: Transition) -> usize {
        self.transitions.push(t);
        self.transitions.len() - 1
    }

    /// `ATNState.addTransition`.
    pub fn add_transition(&mut self, state: usize, t: Transition) -> usize {
        let eps = t.is_epsilon();
        let id = self.push_transition(t);
        let s = &mut self.states[state];
        if s.transitions.is_empty() {
            s.epsilon_only = eps;
        } else if s.epsilon_only != eps {
            s.epsilon_only = false;
        }
        s.transitions.push(id);
        id
    }

    pub fn transition(&self, id: usize) -> &Transition {
        &self.transitions[id]
    }

    /// The state's optimized transitions as objects.
    pub fn optimized_of(&self, state: usize) -> impl Iterator<Item = &Transition> {
        self.states[state]
            .optimized_transitions()
            .iter()
            .map(|&i| &self.transitions[i])
    }

    /// Replaces the state's optimized transitions the way the optimizer does: removes them all if
    /// the state is optimized, then `addOptimizedTransition` each (which makes a new list only
    /// on the first add, so an empty list leaves an unoptimized state as it was).
    pub(crate) fn set_optimized(&mut self, state: usize, list: Vec<usize>) {
        let s = &mut self.states[state];
        if s.optimized.is_some() || !list.is_empty() {
            s.optimized = Some(list);
        }
    }

    pub(crate) fn new_transition(&mut self, t: Transition) -> usize {
        self.push_transition(t)
    }
}
