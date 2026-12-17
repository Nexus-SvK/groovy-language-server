//! Groovy's parser: what the generated `GroovyParser` (run as `GroovyLangParser` with
//! `DescriptiveErrorStrategy`, as `AstBuilder.buildCST` sets it up) does, walking the ATN.
//!
//! The walk follows the generated code, not ANTLR's `ParserInterpreter`: LL(1) decisions test
//! `LA(1)` (see `ll1`), the others call `adaptivePredict` (`predict`); a `+` loop runs its block
//! once before predicting; left-recursive `expression` builds its contexts as the generated code
//! does. Groovy's predicates, the `t` arguments, locals and return values and the switch
//! expression counter are ported by hand (`data/parser-rules.json` has what the grammar text
//! adds to the ATN).

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::atn::state_type::*;
use crate::atn::{Atn, TransitionKind};
use crate::chars;
use crate::interval::{EOF, IntervalSet};
use crate::lexer::{LexError, Lexer};
use crate::ll1;
use crate::tokens::TokenStream;
use crate::{Grammar, Recognizer};

pub type CtxId = usize;

#[derive(Debug, Clone)]
pub enum Child {
    Token(usize),
    Ctx(CtxId),
}

/// A `ParserRuleContext`.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub rule: usize,
    pub parent: Option<CtxId>,
    pub invoking_state: i32,
    pub children: Vec<Child>,
    /// The generated context class (without `Context`).
    pub class: String,
    pub t: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecKind {
    NoViableAlt { start: usize },
    InputMismatch,
    FailedPredicate { predicate: String },
    LexerNoViableAlt,
}

/// A `RecognitionException`.
#[derive(Debug, Clone)]
pub struct RecErr {
    pub kind: RecKind,
    pub offending: Option<usize>,
    pub state: i32,
    pub ctx: Option<CtxId>,
}

/// How a rule method left: a `RecognitionException` (caught by the innermost rule), the
/// `ParseCancellationException` the error strategy throws, or an error nothing catches.
#[derive(Debug, Clone)]
pub enum Unwind {
    Recog(RecErr),
    Cancel(RecErr),
    Fatal(LexError),
}

impl From<LexError> for Unwind {
    fn from(e: LexError) -> Self {
        match e {
            LexError::NoViableAlt => Unwind::Recog(RecErr {
                kind: RecKind::LexerNoViableAlt,
                offending: None,
                state: -1,
                ctx: None,
            }),
            other => Unwind::Fatal(other),
        }
    }
}

pub type PResult<T> = Result<T, Unwind>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Sll,
    Ll,
}

/// An error a listener got: source ("lexer" or "parser"), line, column (1-based), message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    pub source: &'static str,
    pub line: i32,
    pub column: i32,
    pub message: Option<String>,
    /// How many lexer errors came before this one.
    pub after_lexer: usize,
}

/// What the generated parser adds to the ATN, per rule.
#[derive(Debug, Default)]
pub struct RuleInfo {
    pub context: String,
    pub has_t: bool,
    pub labels: Vec<Option<String>>,
    pub primary: Vec<String>,
    pub recursive: Vec<String>,
    /// callee rule index -> t argument (`None` = the caller's t).
    pub t_args: HashMap<usize, Option<i32>>,
}

#[derive(Debug, Clone, Copy)]
enum Action {
    SetT(i32),
    TFromPathElement,
    Nothing,
}

/// Facts about the parser ATN the walk needs, computed once.
pub struct ParserInfo {
    pub rules: Vec<RuleInfo>,
    /// Per decision: the LL(1) lookahead sets, or `None` for `adaptivePredict`.
    pub ll1: Vec<Option<Vec<IntervalSet>>>,
    actions: HashMap<usize, Action>,
    /// Per rule: the state of its outer alternatives block (labelled rules).
    outer_block: Vec<Option<usize>>,
    /// Token types by name.
    pub types: HashMap<String, i32>,
    pub modifiers: Vec<i32>,
    pub expression_rule: usize,
    pub rule_names: Vec<String>,
}

static RULES: &str = include_str!("../data/parser-rules.json");

fn load_info(g: &Grammar) -> ParserInfo {
    let atn = &g.parser.atn;
    let v: Value = serde_json::from_str(RULES).unwrap_or(Value::Null);
    let names = &g.parser.rule_names;
    let index_of = |n: &str| names.iter().position(|x| x == n);
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    };
    let mut rules: Vec<RuleInfo> = names.iter().map(|_| RuleInfo::default()).collect();
    for r in v["rules"].as_array().into_iter().flatten() {
        let Some(i) = r["name"].as_str().and_then(index_of) else {
            continue;
        };
        let info = &mut rules[i];
        info.context = r["context"].as_str().unwrap_or_default().to_owned();
        info.has_t = r["t"].as_bool().unwrap_or(false);
        info.labels = r["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| l.as_str().map(str::to_owned))
            .collect();
        info.primary = strings(&r["primary"]);
        info.recursive = strings(&r["recursive"]);
        for (callee, arg) in r["calls"].as_object().into_iter().flatten() {
            if let (Some(c), Some(a)) = (index_of(callee), arg.as_str()) {
                if a == "$t" {
                    info.t_args.insert(c, None);
                } else if let Ok(n) = a.parse::<i32>() {
                    info.t_args.insert(c, Some(n));
                }
            }
        }
    }
    // Actions, by rule and in state order (the grammar's order).
    let mut by_rule: HashMap<usize, Vec<usize>> = HashMap::new();
    for s in &atn.states {
        for &tid in &s.transitions {
            if matches!(atn.transitions[tid].kind, TransitionKind::Action { .. }) {
                by_rule
                    .entry(s.rule_index as usize)
                    .or_default()
                    .push(s.number);
            }
        }
    }
    let mut actions = HashMap::new();
    for (rule, mut states) in by_rule {
        states.sort_unstable();
        let values: Vec<Action> = match names[rule].as_str() {
            "classDeclaration" => (0..6).map(Action::SetT).collect(),
            "pathElement" => [6, 1, 3, 2, 4, 5].into_iter().map(Action::SetT).collect(),
            "pathExpression" => vec![Action::TFromPathElement],
            _ => vec![],
        };
        for (i, s) in states.into_iter().enumerate() {
            actions.insert(s, values.get(i).copied().unwrap_or(Action::Nothing));
        }
    }
    let outer_block = (0..names.len())
        .map(|r| {
            let start = atn.rule_to_start[r];
            let target = atn.transitions[*atn.states[start].transitions.first()?].target;
            (atn.states[target].kind == BLOCK_START).then_some(target)
        })
        .collect();
    let ll1 = atn
        .decision_to_state
        .iter()
        .map(|&s| {
            if atn.states[s].transitions.len() < 2 {
                None
            } else {
                ll1::decision_look(atn, s)
            }
        })
        .collect();
    let types: HashMap<String, i32> = g
        .parser
        .symbolic_names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.clone().map(|n| (n, i as i32)))
        .collect();
    let modifiers = [
        "DEF",
        "VAR",
        "NATIVE",
        "SYNCHRONIZED",
        "TRANSIENT",
        "VOLATILE",
        "PUBLIC",
        "PROTECTED",
        "PRIVATE",
        "STATIC",
        "ABSTRACT",
        "SEALED",
        "NON_SEALED",
        "FINAL",
        "STRICTFP",
        "DEFAULT",
    ]
    .iter()
    .filter_map(|n| types.get(*n).copied())
    .chain(std::iter::once(-999))
    .collect();
    ParserInfo {
        rules,
        ll1,
        actions,
        outer_block,
        types,
        modifiers,
        expression_rule: index_of("expression").unwrap_or(usize::MAX),
        rule_names: names.clone(),
    }
}

impl ParserInfo {
    /// The rule whose context class rule `rule` uses (`baseContext`): what its contexts'
    /// `getRuleIndex()` returns.
    pub fn context_rule(&self, rule: usize) -> usize {
        let context = &self.rules[rule].context;
        self.rule_names
            .iter()
            .position(|n| {
                let mut c = n.chars();
                c.next()
                    .is_some_and(|f| f.to_uppercase().chain(c).collect::<String>() == *context)
            })
            .unwrap_or(rule)
    }
}

pub fn info() -> Result<&'static ParserInfo, String> {
    static CELL: OnceLock<Result<ParserInfo, String>> = OnceLock::new();
    CELL.get_or_init(|| crate::grammar().map(load_info))
        .as_ref()
        .map_err(Clone::clone)
}

/// `DescriptiveErrorStrategy.escapeWSAndQuote`.
pub fn escape_ws_and_quote(s: &str) -> String {
    format!(
        "'{}'",
        s.replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    )
}

pub struct Parser<'g> {
    pub(crate) atn: &'g Atn,
    pub(crate) info: &'g ParserInfo,
    pub tokens: TokenStream<'g>,
    pub ctxs: Vec<Ctx>,
    pub(crate) ctx: Option<CtxId>,
    pub(crate) state: i32,
    pub(crate) precedence: Vec<i32>,
    pub mode: Mode,
    pub listening: bool,
    pub errors: Vec<Reported>,
    error_recovery: bool,
    in_switch_expression_level: i32,
    pub(crate) user_wants_ctx: bool,
    pub(crate) cur_decision: Option<usize>,
    /// `adaptivePredict` calls: "decision:index:alt", ":E<start>-<offending>" or ":X".
    pub trace: Vec<String>,
}

impl<'g> Parser<'g> {
    pub fn new(
        lexer: &'g Recognizer,
        parser: &'g Recognizer,
        info: &'g ParserInfo,
        text: &str,
    ) -> Self {
        Parser {
            atn: &parser.atn,
            info,
            tokens: TokenStream::new(Lexer::new(lexer, text)),
            ctxs: Vec::new(),
            ctx: None,
            state: -1,
            precedence: vec![0],
            mode: Mode::Sll,
            listening: false,
            errors: Vec::new(),
            error_recovery: false,
            in_switch_expression_level: 0,
            user_wants_ctx: true,
            cur_decision: None,
            trace: Vec::new(),
        }
    }

    pub fn ty(&self, name: &str) -> i32 {
        self.info.types.get(name).copied().unwrap_or(i32::MIN)
    }

    // ---- contexts ----

    pub(crate) fn ctx_is_empty(&self, c: CtxId) -> bool {
        self.ctxs[c].invoking_state == -1
    }

    pub(crate) fn ctx_parent(&self, c: CtxId) -> Option<CtxId> {
        self.ctxs[c].parent
    }

    fn new_ctx(&mut self, rule: usize, parent: Option<CtxId>, invoking_state: i32) -> CtxId {
        let class = self.info.rules[rule].context.clone();
        self.ctxs.push(Ctx {
            rule,
            parent,
            invoking_state,
            children: Vec::new(),
            class,
            t: 0,
        });
        self.ctxs.len() - 1
    }

    fn add_child(&mut self, parent: CtxId, child: Child) {
        self.ctxs[parent].children.push(child);
    }

    fn current(&self) -> CtxId {
        self.ctx.unwrap_or(0)
    }

    // ---- Parser ----

    fn current_token(&mut self) -> PResult<usize> {
        Ok(self.tokens.lt(1)?)
    }

    /// `Parser.consume` after a match: the token becomes a child of the current context.
    fn consume(&mut self) -> PResult<()> {
        let o = self.current_token()?;
        if self.tokens.get(o).ty != EOF {
            self.tokens.consume()?;
        }
        let c = self.current();
        self.add_child(c, Child::Token(o));
        Ok(())
    }

    fn input_mismatch(&mut self) -> PResult<RecErr> {
        let offending = self.current_token()?;
        Ok(RecErr {
            kind: RecKind::InputMismatch,
            offending: Some(offending),
            state: self.state,
            ctx: self.ctx,
        })
    }

    /// `DescriptiveErrorStrategy.recoverInline`: report (LL) and cancel.
    fn recover_inline(&mut self) -> PResult<()> {
        let e = self.input_mismatch()?;
        Err(self.recover(e))
    }

    fn match_token(&mut self, ttype: i32) -> PResult<()> {
        let t = self.current_token()?;
        if self.tokens.get(t).ty == ttype {
            self.error_recovery = false;
            self.consume()
        } else {
            self.recover_inline()
        }
    }

    fn no_viable_alt_here(&mut self) -> PResult<RecErr> {
        let t = self.current_token()?;
        Ok(RecErr {
            kind: RecKind::NoViableAlt { start: t },
            offending: Some(t),
            state: self.state,
            ctx: self.ctx,
        })
    }

    // ---- error reporting ----

    fn notify(&mut self, offending: Option<usize>, message: Option<String>) {
        let (line, column) = match offending {
            Some(t) => {
                let t = self.tokens.get(t);
                (t.line, t.column)
            }
            None => (-1, -1),
        };
        if self.listening {
            let after_lexer = self.tokens.lexer.errors.len();
            self.errors.push(Reported {
                source: "parser",
                line,
                column: column + 1,
                message,
                after_lexer,
            });
        }
    }

    fn message(&self, e: &RecErr) -> Option<String> {
        match &e.kind {
            RecKind::NoViableAlt { start } => {
                let s = self.tokens.get(*start);
                let input = if s.ty == EOF {
                    "<EOF>".to_owned()
                } else {
                    let off = e.offending.map_or(s.stop, |o| self.tokens.get(o).stop);
                    self.tokens
                        .lexer
                        .text_of(i64::from(s.start), i64::from(off))
                };
                Some(format!("Unexpected input: {}", escape_ws_and_quote(&input)))
            }
            RecKind::InputMismatch => {
                let text = e.offending.map_or_else(
                    || "<no token>".to_owned(),
                    |o| self.tokens.lexer.token_text(self.tokens.get(o)),
                );
                Some(format!("Unexpected input: {}", escape_ws_and_quote(&text)))
            }
            RecKind::FailedPredicate { predicate } => {
                Some(format!("failed predicate: {{{predicate}}}?"))
            }
            RecKind::LexerNoViableAlt => None,
        }
    }

    /// `DefaultErrorStrategy.reportError` (in the rule's catch).
    fn report_error(&mut self, e: &RecErr) {
        if self.error_recovery {
            return;
        }
        self.error_recovery = true;
        let msg = self.message(e);
        self.notify(e.offending, msg);
    }

    /// `DescriptiveErrorStrategy.recover`: report in LL mode, then cancel.
    fn recover(&mut self, e: RecErr) -> Unwind {
        if self.mode == Mode::Ll && e.kind != RecKind::LexerNoViableAlt {
            let msg = self.message(&e);
            self.notify(e.offending, msg);
        }
        Unwind::Cancel(e)
    }

    /// The generated rule's `catch (RecognitionException re)`.
    fn catch(&mut self, r: PResult<()>) -> PResult<()> {
        match r {
            Err(Unwind::Recog(e)) => {
                self.report_error(&e);
                Err(self.recover(e))
            }
            other => other,
        }
    }

    // ---- Groovy's predicates ----

    /// `GroovyParser.sempred`.
    pub(crate) fn sempred(&mut self, ctx: Option<CtxId>, pred: i32) -> PResult<bool> {
        Ok(match pred {
            0 => {
                let t1 = self.tokens.la(1)?;
                let ok = [
                    self.ty("Identifier"),
                    self.ty("CapitalizedIdentifier"),
                    self.ty("StringLiteral"),
                    self.ty("YIELD"),
                ]
                .contains(&t1)
                    && self.tokens.la(2)? == self.ty("LPAREN");
                !ok
            }
            1 => ctx.is_some_and(|c| self.ctxs[c].t == 2),
            2 => !self.is_invalid_local_variable_declaration()?,
            3 => self.in_switch_expression_level > 0,
            19 => {
                // `$expression.ctx`: the context the `expression` call returned
                let expr = ctx.and_then(|c| {
                    self.ctxs[c].children.iter().rev().find_map(|ch| match ch {
                        Child::Ctx(x) if self.ctxs[*x].rule == self.info.expression_rule => {
                            Some(*x)
                        }
                        _ => None,
                    })
                });
                !self.is_following_arguments_or_closure(expr)?
            }
            20 => self.tokens.la(2)? == self.ty("DOT"),
            _ => true,
        })
    }

    pub(crate) fn precpred(&self, precedence: i32) -> bool {
        precedence >= *self.precedence.last().unwrap_or(&0)
    }

    fn is_following_arguments_or_closure(&self, expr: Option<CtxId>) -> PResult<bool> {
        let Some(e) = expr else {
            return Ok(false);
        };
        if self.ctxs[e].class != "PostfixExprAlt" {
            return Ok(false);
        }
        let first_ctx = |c: CtxId| match self.ctxs[c].children.first() {
            Some(Child::Ctx(x)) => Some(*x),
            _ => None,
        };
        let path = first_ctx(e).and_then(first_ctx);
        match path {
            Some(p) if self.ctxs[p].class == "PathExpression" => {
                Ok(self.ctxs[p].t == 2 || self.ctxs[p].t == 3)
            }
            _ => Err(Unwind::Fatal(LexError::Other(
                "GroovyBugError: Unexpected structure of expression context".to_owned(),
            ))),
        }
    }

    fn is_invalid_local_variable_declaration(&mut self) -> PResult<bool> {
        let dot = self.ty("DOT");
        let (lt, lbrack) = (self.ty("LT"), self.ty("LBRACK"));
        let mut index = 2;
        let mut type2 = self.tokens.la(index)?;
        if type2 == dot {
            let mut n;
            loop {
                index += 2;
                n = self.tokens.la(index)?;
                if n != dot {
                    break;
                }
            }
            if n == lt || n == lbrack {
                return Ok(false);
            }
            index -= 1;
            type2 = self.tokens.la(index + 1)?;
        } else {
            index = 1;
        }
        let token = self.tokens.lt(index)?;
        let token_type = self.tokens.get(token).ty;
        let type3 = self.tokens.la(index + 2)?;
        let text = self.tokens.lexer.token_text(self.tokens.get(token));
        let cp = text.chars().next().map_or(0, |c| c as i32);
        Ok(!(token_type == self.ty("BuiltInPrimitiveType")
            || self.info.modifiers.contains(&token_type))
            && !chars::is_upper_case(cp)
            && cp != '@' as i32
            && !(type3 == self.ty("ASSIGN") || type2 == lt || type2 == lbrack))
    }

    // ---- the walk ----

    /// The decision at state `s`: which transition (1-based) the generated code takes.
    fn decide(&mut self, s: usize) -> PResult<u32> {
        let st = &self.atn.states[s];
        let n = st.transitions.len();
        if n < 2 || !st.is_decision() || st.kind == PLUS_BLOCK_START {
            return Ok(1);
        }
        let decision = st.decision as usize;
        let kind = st.kind;
        let optional = kind == BLOCK_START
            && st.end_state.is_some_and(|end| {
                st.transitions
                    .last()
                    .is_some_and(|&t| self.atn.transitions[t].target == end)
            });
        if let Some(looks) = &self.info.ll1[decision] {
            let la = self.tokens.la(1)?;
            let hit = looks.iter().position(|l| l.contains(la));
            return match kind {
                STAR_LOOP_ENTRY | PLUS_LOOP_BACK => Ok(if hit == Some(0) { 1 } else { 2 }),
                _ => match hit {
                    Some(i) if !(optional && i == n - 1) => Ok(i as u32 + 1),
                    _ if optional => Ok(n as u32),
                    _ => {
                        let e = self.no_viable_alt_here()?;
                        Err(Unwind::Recog(e))
                    }
                },
            };
        }
        let outer = self.current();
        let index = self.tokens.index();
        match self.adaptive_predict(decision, outer, false) {
            Ok(alt) => {
                self.trace.push(format!("{decision}:{index}:{alt}"));
                Ok(alt)
            }
            Err(Unwind::Recog(e)) => {
                if let RecKind::NoViableAlt { start } = e.kind {
                    self.trace.push(format!(
                        "{decision}:{index}:E{start}-{}",
                        e.offending.map_or(-2, |o| o as i64)
                    ));
                } else {
                    self.trace.push(format!("{decision}:{index}:X"));
                }
                Err(Unwind::Recog(e))
            }
            Err(e) => {
                self.trace.push(format!("{decision}:{index}:X"));
                Err(e)
            }
        }
    }

    /// Invokes rule `rule` from state `from` (a rule transition) with precedence `prec`.
    fn invoke(&mut self, rule: usize, from: i32, prec: i32) -> PResult<()> {
        self.state = from;
        let caller = self.ctx;
        let t_arg = caller.and_then(|c| {
            let ci = &self.ctxs[c];
            self.info.rules[ci.rule]
                .t_args
                .get(&rule)
                .map(|a| a.unwrap_or(ci.t))
        });
        if self.atn.states[self.atn.rule_to_start[rule]].is_precedence_rule {
            return self.recursion_rule(rule, prec);
        }
        let local = self.new_ctx(rule, caller, self.state);
        if self.info.rules[rule].has_t
            && let Some(t) = t_arg
        {
            self.ctxs[local].t = t;
        }
        // enterRule: a lexer error from LT(1) leaves before the rule's try, so neither its catch
        // nor its exitRule runs
        self.state = self.atn.rule_to_start[rule] as i32;
        self.ctx = Some(local);
        self.tokens.lt(1)?;
        if let Some(p) = caller {
            self.add_child(p, Child::Ctx(local));
        }
        let is_switch = self.info.rules[rule].context == "SwitchExpression";
        if is_switch {
            self.in_switch_expression_level += 1;
        }
        if self.info.rules[rule].labels.len() == 1
            && let Some(Some(l)) = self.info.rules[rule].labels.first()
        {
            self.ctxs[local].class = l.clone();
        }
        let body = self.walk(self.atn.rule_to_start[rule], rule);
        if body.is_ok() && is_switch {
            self.in_switch_expression_level -= 1;
        }
        let result = self.catch(body);
        // exitRule
        self.state = self.ctxs[local].invoking_state;
        self.ctx = self.ctxs[local].parent;
        result
    }

    /// A left-recursive rule (`expression`), as its generated method builds contexts.
    fn recursion_rule(&mut self, rule: usize, prec: i32) -> PResult<()> {
        let parent = self.ctx;
        let parent_state = self.state;
        let local = self.new_ctx(rule, parent, parent_state);
        let start = self.atn.rule_to_start[rule];
        // enterRecursionRule
        self.state = start as i32;
        self.precedence.push(prec);
        self.ctx = Some(local);
        self.tokens.lt(1)?;
        let body = self.walk(start, rule);
        let result = self.catch(body);
        // unrollRecursionContexts(parent)
        self.precedence.pop();
        let ret = self.current();
        self.ctx = parent;
        self.ctxs[ret].parent = parent;
        if let Some(p) = parent {
            self.add_child(p, Child::Ctx(ret));
        }
        result
    }

    /// Walks rule `rule`'s ATN from its start state to its stop state.
    fn walk(&mut self, start: usize, rule: usize) -> PResult<()> {
        let precedence_rule = self.atn.states[start].is_precedence_rule;
        let outer_block = self.info.outer_block[rule];
        // the block of recursive alternatives a precedence loop entry leads to
        let mut recursive_block: Option<usize> = None;
        let mut p = start;
        let mut previous = start;
        loop {
            let st = &self.atn.states[p];
            if st.kind == RULE_STOP {
                return Ok(());
            }
            // a star loop re-predicts after `setState(loopBack)`: the state stays the loop back's
            let from_loop_back =
                st.kind == STAR_LOOP_ENTRY && self.atn.states[previous].kind == STAR_LOOP_BACK;
            if st.is_decision() && st.transitions.len() > 1 && !from_loop_back {
                self.state = p as i32;
            }
            if from_loop_back {
                self.state = previous as i32;
            }
            let alt = self.decide(p)?;
            let st = &self.atn.states[p];
            let Some(&tid) = st.transitions.get(alt as usize - 1) else {
                let e = self.no_viable_alt_here()?;
                return Err(Unwind::Recog(e));
            };
            // labels
            if Some(p) == outer_block {
                let info = &self.info.rules[rule];
                let label = if precedence_rule {
                    info.primary.get(alt as usize - 1).cloned()
                } else {
                    info.labels.get(alt as usize - 1).cloned().flatten()
                };
                if let Some(l) = label {
                    let c = self.current();
                    self.ctxs[c].class = l;
                }
            }
            if st.kind == STAR_LOOP_ENTRY && st.precedence_rule_decision && alt == 1 {
                recursive_block = Some(self.atn.transitions[tid].target);
            }
            if precedence_rule && Some(p) == recursive_block {
                // a recursive alternative: new context with the previous one as first child
                let previous = self.current();
                let (pp, ps) = (
                    self.ctxs[previous].parent,
                    self.ctxs[previous].invoking_state,
                );
                let local = self.new_ctx(rule, pp, ps);
                if let Some(l) = self.info.rules[rule].recursive.get(alt as usize - 1) {
                    self.ctxs[local].class = l.clone();
                }
                self.ctxs[previous].parent = Some(local);
                self.ctxs[previous].invoking_state = start as i32;
                self.ctx = Some(local);
                self.add_child(local, Child::Ctx(previous));
            }
            let t = &self.atn.transitions[tid];
            let target = t.target;
            match &t.kind {
                TransitionKind::Atom(label) => {
                    self.state = p as i32;
                    self.match_token(*label)?;
                }
                TransitionKind::Set(set) => {
                    self.state = p as i32;
                    let la = self.tokens.la(1)?;
                    if set.contains(la) {
                        self.error_recovery = false;
                        self.consume()?;
                    } else {
                        self.recover_inline()?;
                    }
                }
                TransitionKind::NotSet(set) => {
                    self.state = p as i32;
                    let la = self.tokens.la(1)?;
                    if la <= 0 || set.contains(la) {
                        self.recover_inline()?;
                    } else {
                        self.error_recovery = false;
                        self.consume()?;
                    }
                }
                TransitionKind::Wildcard => {
                    self.state = p as i32;
                    let t = self.current_token()?;
                    if self.tokens.get(t).ty > 0 {
                        self.error_recovery = false;
                        self.consume()?;
                    } else {
                        self.recover_inline()?;
                    }
                }
                TransitionKind::Range { from, to } => {
                    self.state = p as i32;
                    let la = self.tokens.la(1)?;
                    if (*from..=*to).contains(&la) {
                        self.error_recovery = false;
                        self.consume()?;
                    } else {
                        self.recover_inline()?;
                    }
                }
                TransitionKind::Rule {
                    rule_index,
                    precedence,
                    follow,
                    ..
                } => {
                    let (callee, prec, follow) = (*rule_index as usize, *precedence, *follow);
                    self.invoke(callee, p as i32, prec)?;
                    previous = p;
                    p = follow;
                    continue;
                }
                TransitionKind::Predicate { pred_index, .. } => {
                    let pred = *pred_index;
                    self.state = p as i32;
                    let ctx = self.ctx;
                    if !self.sempred(ctx, pred)? {
                        let offending = self.current_token()?;
                        return Err(Unwind::Recog(RecErr {
                            kind: RecKind::FailedPredicate {
                                predicate: PREDICATES
                                    .iter()
                                    .find(|(i, _)| *i == pred)
                                    .map_or("", |(_, s)| s)
                                    .to_owned(),
                            },
                            offending: Some(offending),
                            state: self.state,
                            ctx: self.ctx,
                        }));
                    }
                }
                TransitionKind::Precedence(prec) => {
                    let prec = *prec;
                    self.state = p as i32;
                    if !self.precpred(prec) {
                        let offending = self.current_token()?;
                        return Err(Unwind::Recog(RecErr {
                            kind: RecKind::FailedPredicate {
                                predicate: format!("precpred(_ctx, {prec})"),
                            },
                            offending: Some(offending),
                            state: self.state,
                            ctx: self.ctx,
                        }));
                    }
                }
                TransitionKind::Action { .. } => {
                    let c = self.current();
                    match self.info.actions.get(&p) {
                        Some(Action::SetT(v)) => self.ctxs[c].t = *v,
                        Some(Action::TFromPathElement) => {
                            let t = self.ctxs[c].children.iter().rev().find_map(|ch| match ch {
                                Child::Ctx(x) if self.ctxs[*x].class == "PathElement" => {
                                    Some(self.ctxs[*x].t)
                                }
                                _ => None,
                            });
                            self.ctxs[c].t = t.unwrap_or(0);
                        }
                        _ => {}
                    }
                }
                TransitionKind::Epsilon { .. } => {}
            }
            previous = p;
            p = target;
        }
    }

    /// `compilationUnit()`.
    fn compilation_unit(&mut self) -> PResult<CtxId> {
        // the root context is the first one this call creates; it takes the current context
        // and state as parent and invoking state, as `new CompilationUnitContext(_ctx, getState())`
        let root = self.ctxs.len();
        self.invoke(0, self.state, 0).map(|()| root)
    }
}

/// The text of each parser predicate in the grammar, by predicate index.
const PREDICATES: &[(i32, &str)] = &[
    (0, "!SemanticPredicates.isInvalidMethodDeclaration(_input)"),
    (1, "2 == $t"),
    (
        2,
        "!SemanticPredicates.isInvalidLocalVariableDeclaration(_input)",
    ),
    (3, "inSwitchExpressionLevel > 0"),
    (
        19,
        "!SemanticPredicates.isFollowingArgumentsOrClosure($expression.ctx)",
    ),
    (20, "_input.LT(2).getType() == DOT"),
];

/// How one parse phase ended.
#[derive(Debug, Clone)]
pub enum Outcome {
    Ok,
    Failed(Unwind),
}

pub struct Phase {
    pub mode: Mode,
    pub trace: Vec<String>,
    pub outcome: Outcome,
}

/// The result of `AstBuilder.buildCST`.
pub struct Parsed<'g> {
    pub parser: Parser<'g>,
    pub phases: Vec<Phase>,
    pub tree: Option<CtxId>,
}

/// Parses `text` as `AstBuilder.buildCST` does: SLL without listeners; if that fails (and not
/// with a lexer `GroovySyntaxError`), LL from the first token with Groovy's listener.
pub fn parse<'g>(g: &'g Grammar, info: &'g ParserInfo, text: &str) -> Parsed<'g> {
    let mut parser = Parser::new(&g.lexer, &g.parser, info, text);
    let mut phases = Vec::new();
    parser.mode = Mode::Sll;
    parser.listening = false;
    parser.tokens.lexer.listening = false;
    parser.state = -1;
    let first = parser.compilation_unit();
    let sll_trace = std::mem::take(&mut parser.trace);
    let mut tree = None;
    match first {
        Ok(root) => {
            phases.push(Phase {
                mode: Mode::Sll,
                trace: sll_trace,
                outcome: Outcome::Ok,
            });
            tree = Some(root);
        }
        Err(e) => {
            let lexer_error = matches!(e, Unwind::Fatal(LexError::Syntax { .. }));
            phases.push(Phase {
                mode: Mode::Sll,
                trace: sll_trace,
                outcome: Outcome::Failed(e),
            });
            if !lexer_error {
                let seek = parser.tokens.seek(0);
                parser.mode = Mode::Ll;
                parser.listening = true;
                parser.tokens.lexer.listening = true;
                let second = match seek {
                    Ok(()) => parser.compilation_unit(),
                    Err(e) => Err(Unwind::from(e)),
                };
                let ll_trace = std::mem::take(&mut parser.trace);
                match second {
                    Ok(root) => {
                        tree = Some(root);
                        phases.push(Phase {
                            mode: Mode::Ll,
                            trace: ll_trace,
                            outcome: Outcome::Ok,
                        });
                    }
                    Err(e) => phases.push(Phase {
                        mode: Mode::Ll,
                        trace: ll_trace,
                        outcome: Outcome::Failed(e),
                    }),
                }
            }
        }
    }
    Parsed {
        parser,
        phases,
        tree,
    }
}

impl Parser<'_> {
    /// The errors Groovy's listeners got, lexer and parser, in the order they came.
    pub fn all_errors(&self) -> Vec<Reported> {
        let lexer: Vec<Reported> = self
            .tokens
            .lexer
            .errors
            .iter()
            .enumerate()
            .map(|(i, (line, column, message))| Reported {
                source: "lexer",
                line: *line,
                column: *column,
                message: Some(message.clone()),
                after_lexer: i,
            })
            .collect();
        let mut out = Vec::new();
        let mut next = 0;
        for e in &self.errors {
            while next < e.after_lexer && next < lexer.len() {
                out.push(lexer[next].clone());
                next += 1;
            }
            out.push(e.clone());
        }
        out.extend(lexer.into_iter().skip(next));
        out
    }

    /// The parse tree as `oracle/ParseTrace.java` prints it.
    pub fn dump(&self, c: CtxId) -> String {
        let mut s = String::new();
        self.dump_into(c, &mut s);
        s
    }

    fn dump_into(&self, c: CtxId, s: &mut String) {
        let ctx = &self.ctxs[c];
        s.push('(');
        s.push_str(&ctx.class);
        if self.info.rules[ctx.rule].has_t {
            s.push_str(&format!(" t={}", ctx.t));
        }
        for ch in &ctx.children {
            s.push(' ');
            match ch {
                Child::Token(t) => s.push_str(&t.to_string()),
                Child::Ctx(x) => self.dump_into(*x, s),
            }
        }
        s.push(')');
    }
}
