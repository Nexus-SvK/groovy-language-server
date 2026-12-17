//! Groovy's lexer: `GroovyLangLexer` (with its `GroovyLexer` members, predicates and actions)
//! running on a port of the fork's `Lexer` and `LexerATNSimulator`.
//!
//! The simulator runs the ATN for every token instead of building the fork's DFA cache. The
//! cache only memoizes ATN results, and edges that went through a predicate are never cached,
//! so the tokens are the same.

use std::collections::HashSet;
use std::rc::Rc;

use crate::Recognizer;
use crate::atn::state_type::*;
use crate::atn::{Atn, LexerAction, Transition, TransitionKind};
use crate::chars;
use crate::interval::EOF;

pub const DEFAULT_CHANNEL: i32 = 0;
pub const HIDDEN: i32 = 1;
const INVALID_TYPE: i32 = 0;
const MORE: i32 = -2;
const SKIP: i32 = -3;
const MIN_CHAR: i32 = 0;
const MAX_CHAR: i32 = 0x10FFFF;

/// A token as `CommonToken` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub ty: i32,
    pub channel: i32,
    pub start: i32,
    pub stop: i32,
    pub line: i32,
    /// `charPositionInLine`, 0-based, in code points.
    pub column: i32,
    /// Set when the lexer set the text explicitly (`_text`); otherwise the input slice.
    pub text: Option<String>,
}

/// Why `nextToken` threw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexError {
    /// `LexerNoViableAltException` (rethrown by `GroovyLangLexer.recover`).
    NoViableAlt,
    /// `GroovySyntaxError` from a `require` in a lexer action (source LEXER).
    Syntax {
        message: String,
        line: i32,
        column: i32,
    },
    /// Any other exception (`kind: message`).
    Other(String),
}

/// A lexer action in an executor; custom actions matched before the token's last character
/// carry their offset from the token start (`LexerIndexedCustomAction`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ExecAction {
    Plain(usize),
    Indexed(i32, usize),
}

/// A singleton prediction context: the stack of return states (the lexer never merges).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Ctx {
    Empty,
    Push(usize, Rc<Ctx>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Config {
    state: usize,
    alt: u32,
    ctx: Rc<Ctx>,
    exec: Option<Rc<Vec<ExecAction>>>,
    non_greedy: bool,
}

/// `OrderedATNConfigSet` for the lexer: insertion order, equal configs added once.
#[derive(Debug, Default, Clone)]
struct ConfigSet {
    list: Vec<Config>,
    seen: HashSet<Config>,
    has_semantic: bool,
}

impl ConfigSet {
    fn add(&mut self, c: Config) {
        if self.seen.insert(c.clone()) {
            self.list.push(c);
        }
    }
}

struct Accept {
    index: usize,
    line: i32,
    char_pos: i32,
    prediction: i32,
    exec: Option<Rc<Vec<ExecAction>>>,
}

/// Token types Groovy's lexer members refer to.
struct Types {
    try_: i32,
    rollback_one: i32,
    gstring_end: i32,
    regex_check: Vec<i32>,
}

fn token_type(r: &Recognizer, name: &str) -> i32 {
    r.symbolic_names
        .iter()
        .position(|n| n.as_deref() == Some(name))
        .map_or(INVALID_TYPE, |i| i as i32)
}

pub struct Lexer<'g> {
    atn: &'g Atn,
    types: Types,
    input: Vec<i32>,
    index: usize,
    // LexerATNSimulator
    line: i32,
    char_pos: i32,
    start_index: usize,
    s0: Vec<Option<Rc<ConfigSet>>>,
    // Lexer
    mode: i32,
    mode_stack: Vec<i32>,
    ty: i32,
    channel: i32,
    token_start_char_index: usize,
    token_start_line: i32,
    token_start_col: i32,
    text: Option<String>,
    hit_eof: bool,
    token: Option<Token>,
    // GroovyLexer members
    token_index: i64,
    last_token_type: i32,
    invalid_digit_count: i32,
    parens: Vec<(String, i32)>,
    error_ignored: bool,
    /// Whether an error listener is attached (Groovy removes them in SLL mode).
    pub listening: bool,
    /// Errors the listener got: line, column (1-based), message.
    pub errors: Vec<(i32, i32, String)>,
}

impl<'g> Lexer<'g> {
    pub fn new(lexer: &'g Recognizer, text: &str) -> Self {
        let regex_check = [
            "DEC",
            "INC",
            "THIS",
            "RBRACE",
            "RBRACK",
            "RPAREN",
            "GStringEnd",
            "NullLiteral",
            "StringLiteral",
            "BooleanLiteral",
            "IntegerLiteral",
            "FloatingPointLiteral",
            "Identifier",
            "CapitalizedIdentifier",
        ]
        .iter()
        .map(|n| token_type(lexer, n))
        .collect();
        Lexer {
            atn: &lexer.atn,
            types: Types {
                try_: token_type(lexer, "TRY"),
                rollback_one: token_type(lexer, "RollBackOne"),
                gstring_end: token_type(lexer, "GStringEnd"),
                regex_check,
            },
            input: text.chars().map(|c| c as i32).collect(),
            index: 0,
            line: 1,
            char_pos: 0,
            start_index: 0,
            s0: vec![None; lexer.atn.mode_to_start.len()],
            mode: 0,
            mode_stack: Vec::new(),
            ty: INVALID_TYPE,
            channel: DEFAULT_CHANNEL,
            token_start_char_index: 0,
            token_start_line: 0,
            token_start_col: 0,
            text: None,
            hit_eof: false,
            token: None,
            token_index: 0,
            last_token_type: 0,
            invalid_digit_count: 0,
            parens: Vec::new(),
            error_ignored: false,
            listening: true,
            errors: Vec::new(),
        }
    }

    // ---- CodePointCharStream ----

    fn la(&self, i: i32) -> i32 {
        let offset = if i > 0 {
            self.index as i64 + i64::from(i) - 1
        } else if i < 0 {
            self.index as i64 + i64::from(i)
        } else {
            return 0;
        };
        if offset < 0 {
            return EOF;
        }
        self.input.get(offset as usize).copied().unwrap_or(EOF)
    }

    fn seek(&mut self, index: usize) {
        self.index = index.min(self.input.len());
    }

    /// `CodePointCharStream.getText(Interval.of(a, b))`, clamped as Java clamps it.
    pub fn text_of(&self, a: i64, b: i64) -> String {
        let size = self.input.len() as i64;
        let start = a.clamp(0, size);
        let len = (b - a + 1).min(size - start);
        if len <= 0 {
            return String::new();
        }
        self.input[start as usize..(start + len) as usize]
            .iter()
            .filter_map(|&c| char::from_u32(c as u32))
            .collect()
    }

    /// The token's text as `CommonToken.getText()` gives it.
    pub fn token_text(&self, t: &Token) -> String {
        if let Some(text) = &t.text {
            return text.clone();
        }
        let n = self.input.len() as i32;
        if t.start < n && t.stop < n {
            self.text_of(i64::from(t.start), i64::from(t.stop))
        } else {
            "<EOF>".to_owned()
        }
    }

    // ---- LexerATNSimulator ----

    /// `LexerATNSimulator.consume`.
    fn consume(&mut self) -> Result<(), LexError> {
        let c = self.la(1);
        if c == EOF {
            return Err(LexError::Other(
                "IllegalStateException: cannot consume EOF".to_owned(),
            ));
        }
        if c == '\n' as i32 {
            self.line += 1;
            self.char_pos = 0;
        } else {
            self.char_pos += 1;
        }
        self.index += 1;
        Ok(())
    }

    fn match_token(&mut self) -> Result<i32, LexError> {
        self.start_index = self.index;
        let mode = self.mode as usize;
        let s0 = match self.s0.get(mode).cloned().flatten() {
            Some(s0) => s0,
            None => {
                let start = *self
                    .atn
                    .mode_to_start
                    .get(mode)
                    .ok_or_else(|| LexError::Other(format!("no mode {mode}")))?;
                let s0 = Rc::new(self.start_state(start)?);
                if !s0.has_semantic {
                    self.s0[mode] = Some(s0.clone());
                }
                s0
            }
        };
        self.exec_atn(&s0)
    }

    fn accept_of(&self, configs: &ConfigSet) -> Option<(i32, Option<Rc<Vec<ExecAction>>>)> {
        let c = configs
            .list
            .iter()
            .find(|c| self.atn.states[c.state].kind == RULE_STOP)?;
        let rule = self.atn.states[c.state].rule_index as usize;
        let prediction = self
            .atn
            .rule_to_token_type
            .as_ref()
            .and_then(|t| t.get(rule).copied())
            .unwrap_or(INVALID_TYPE);
        Some((prediction, c.exec.clone()))
    }

    fn capture(&self, configs: &ConfigSet) -> Option<Accept> {
        self.accept_of(configs).map(|(prediction, exec)| Accept {
            index: self.index,
            line: self.line,
            char_pos: self.char_pos,
            prediction,
            exec,
        })
    }

    fn exec_atn(&mut self, s0: &ConfigSet) -> Result<i32, LexError> {
        let mut prev = self.capture(s0);
        let mut t = self.la(1);
        let mut s: ConfigSet = s0.clone();
        loop {
            let reach = self.reachable(&s, t)?;
            if reach.list.is_empty() {
                break;
            }
            if t != EOF {
                self.consume()?;
            }
            if let Some(a) = self.capture(&reach) {
                prev = Some(a);
                if t == EOF {
                    break;
                }
            }
            t = self.la(1);
            s = reach;
        }
        // failOrAccept
        match prev {
            Some(a) => {
                self.seek(a.index);
                self.line = a.line;
                self.char_pos = a.char_pos;
                if let Some(exec) = a.exec {
                    self.execute(&exec, self.start_index)?;
                }
                Ok(a.prediction)
            }
            None if t == EOF && self.index == self.start_index => Ok(EOF),
            None => Err(LexError::NoViableAlt),
        }
    }

    fn start_state(&mut self, p: usize) -> Result<ConfigSet, LexError> {
        let mut configs = ConfigSet::default();
        let targets: Vec<usize> = self.atn.states[p]
            .transitions
            .iter()
            .map(|&t| self.atn.transitions[t].target)
            .collect();
        for (i, target) in targets.into_iter().enumerate() {
            let c = Config {
                state: target,
                alt: i as u32 + 1,
                ctx: Rc::new(Ctx::Empty),
                exec: None,
                non_greedy: false,
            };
            self.closure(c, &mut configs, false, false, false)?;
        }
        Ok(configs)
    }

    fn matches(t: &Transition, symbol: i32) -> bool {
        match &t.kind {
            TransitionKind::Atom(l) => *l == symbol,
            TransitionKind::Range { from, to } => *from <= symbol && symbol <= *to,
            TransitionKind::Set(s) => s.contains(symbol),
            TransitionKind::NotSet(s) => {
                (MIN_CHAR..=MAX_CHAR).contains(&symbol) && !s.contains(symbol)
            }
            TransitionKind::Wildcard => (MIN_CHAR..=MAX_CHAR).contains(&symbol),
            _ => false,
        }
    }

    fn reachable(&mut self, closure: &ConfigSet, t: i32) -> Result<ConfigSet, LexError> {
        let mut reach = ConfigSet::default();
        let mut skip_alt = 0;
        for c in &closure.list {
            let current = c.alt == skip_alt;
            if current && c.non_greedy {
                continue;
            }
            let opt = self.atn.states[c.state].optimized_transitions().to_vec();
            for tid in opt {
                let tr = &self.atn.transitions[tid];
                if !Self::matches(tr, t) {
                    continue;
                }
                let target = tr.target;
                let offset = self.index as i32 - self.start_index as i32;
                let exec = c.exec.as_ref().map(|e| fix_offset(e, self.atn, offset));
                let cfg = self.transform(c, target, true, c.ctx.clone(), exec);
                if self.closure(cfg, &mut reach, current, true, t == EOF)? {
                    skip_alt = c.alt;
                    break;
                }
            }
        }
        Ok(reach)
    }

    /// `ATNConfig.transform`: the non-greedy flag is kept only when `check` is set.
    fn transform(
        &self,
        c: &Config,
        target: usize,
        check: bool,
        ctx: Rc<Ctx>,
        exec: Option<Rc<Vec<ExecAction>>>,
    ) -> Config {
        let s = &self.atn.states[target];
        let non_greedy = check && (c.non_greedy || (s.is_decision() && s.non_greedy));
        Config {
            state: target,
            alt: c.alt,
            ctx,
            exec,
            non_greedy,
        }
    }

    fn closure(
        &mut self,
        config: Config,
        configs: &mut ConfigSet,
        mut current: bool,
        speculative: bool,
        treat_eof: bool,
    ) -> Result<bool, LexError> {
        let state = &self.atn.states[config.state];
        if state.kind == RULE_STOP {
            return match &*config.ctx {
                Ctx::Empty => {
                    configs.add(config);
                    Ok(true)
                }
                Ctx::Push(ret, parent) => {
                    let c =
                        self.transform(&config, *ret, false, parent.clone(), config.exec.clone());
                    self.closure(c, configs, current, speculative, treat_eof)
                }
            };
        }
        if !state.epsilon_only && (!current || !config.non_greedy) {
            configs.add(config.clone());
        }
        let opt = state.optimized_transitions().to_vec();
        for tid in opt {
            if let Some(c) = self.epsilon_target(&config, tid, configs, speculative, treat_eof)? {
                current = self.closure(c, configs, current, speculative, treat_eof)?;
            }
        }
        Ok(current)
    }

    fn epsilon_target(
        &mut self,
        config: &Config,
        tid: usize,
        configs: &mut ConfigSet,
        speculative: bool,
        treat_eof: bool,
    ) -> Result<Option<Config>, LexError> {
        let t = &self.atn.transitions[tid];
        let target = t.target;
        let keep = |s: &Self| {
            Some(s.transform(
                config,
                target,
                true,
                config.ctx.clone(),
                config.exec.clone(),
            ))
        };
        Ok(match &t.kind {
            TransitionKind::Rule {
                follow,
                optimized_tail_call,
                ..
            } => {
                // hasEmpty() holds only for the empty context here.
                let has_empty = matches!(*config.ctx, Ctx::Empty);
                if *optimized_tail_call && !has_empty {
                    keep(self)
                } else {
                    let ctx = Rc::new(Ctx::Push(*follow, config.ctx.clone()));
                    Some(self.transform(config, target, true, ctx, config.exec.clone()))
                }
            }
            TransitionKind::Precedence(_) => {
                return Err(LexError::Other(
                    "UnsupportedOperationException: Precedence predicates are not supported in lexers."
                        .to_owned(),
                ));
            }
            TransitionKind::Predicate { pred_index, .. } => {
                let pred = *pred_index;
                configs.has_semantic = true;
                if self.evaluate_predicate(pred, speculative)? {
                    keep(self)
                } else {
                    None
                }
            }
            TransitionKind::Action { action_index, .. } => {
                if matches!(*config.ctx, Ctx::Empty) {
                    let mut actions: Vec<ExecAction> =
                        config.exec.as_deref().cloned().unwrap_or_default();
                    actions.push(ExecAction::Plain(*action_index as usize));
                    Some(self.transform(
                        config,
                        target,
                        true,
                        config.ctx.clone(),
                        Some(Rc::new(actions)),
                    ))
                } else {
                    keep(self)
                }
            }
            TransitionKind::Epsilon { .. } => keep(self),
            TransitionKind::Atom(_) | TransitionKind::Range { .. } | TransitionKind::Set(_) => {
                if treat_eof && Self::matches(t, EOF) {
                    Some(self.transform(
                        config,
                        target,
                        false,
                        config.ctx.clone(),
                        config.exec.clone(),
                    ))
                } else {
                    None
                }
            }
            _ => None,
        })
    }

    fn evaluate_predicate(&mut self, pred: i32, speculative: bool) -> Result<bool, LexError> {
        if !speculative {
            return Ok(self.sempred(pred));
        }
        let (line, char_pos, index) = (self.line, self.char_pos, self.index);
        let result = self.consume().map(|()| self.sempred(pred));
        self.line = line;
        self.char_pos = char_pos;
        self.seek(index);
        result
    }

    /// `LexerActionExecutor.execute`.
    fn execute(&mut self, exec: &[ExecAction], start_index: usize) -> Result<(), LexError> {
        let stop = self.index;
        let mut requires_seek = false;
        let mut result = Ok(());
        for a in exec {
            let action = match *a {
                ExecAction::Indexed(offset, action) => {
                    let at = (start_index as i64 + i64::from(offset)).max(0) as usize;
                    self.seek(at);
                    requires_seek = at != stop;
                    action
                }
                ExecAction::Plain(action) => {
                    if matches!(self.atn.lexer_actions[action], LexerAction::Custom { .. }) {
                        self.seek(stop);
                        requires_seek = false;
                    }
                    action
                }
            };
            result = self.run_action(action);
            if result.is_err() {
                break;
            }
        }
        if requires_seek {
            self.seek(stop);
        }
        result
    }

    fn run_action(&mut self, index: usize) -> Result<(), LexError> {
        match self.atn.lexer_actions[index].clone() {
            LexerAction::Channel(c) => self.channel = c,
            LexerAction::Custom { action_index, .. } => return self.action(action_index),
            LexerAction::Mode(m) => self.mode = m,
            LexerAction::More => self.ty = MORE,
            LexerAction::PopMode => {
                self.pop_mode();
            }
            LexerAction::PushMode(m) => {
                self.mode_stack.push(self.mode);
                self.mode = m;
            }
            LexerAction::Skip => self.ty = SKIP,
            LexerAction::Type(t) => self.ty = t,
        }
        Ok(())
    }

    /// `GroovyLexer.popMode`: an unmatched closer leaves the mode as it is.
    fn pop_mode(&mut self) -> i32 {
        match self.mode_stack.pop() {
            Some(m) => {
                self.mode = m;
                m
            }
            None => i32::MIN,
        }
    }

    // ---- Lexer ----

    /// `Lexer.getText()`.
    fn get_text(&self) -> String {
        match &self.text {
            Some(t) => t.clone(),
            None => self.text_of(self.start_index as i64, self.index as i64 - 1),
        }
    }

    /// `Lexer.nextToken()` with `GroovyLangLexer.recover` (a lexer error stops lexing).
    pub fn next_token(&mut self) -> Result<Token, LexError> {
        'outer: loop {
            if self.hit_eof {
                return Ok(self.emit_eof());
            }
            self.token = None;
            self.channel = DEFAULT_CHANNEL;
            self.token_start_char_index = self.index;
            self.token_start_col = self.char_pos;
            self.token_start_line = self.line;
            self.text = None;
            loop {
                self.ty = INVALID_TYPE;
                let ttype = match self.match_token() {
                    Ok(t) => t,
                    Err(LexError::NoViableAlt) => {
                        self.notify_no_viable_alt();
                        return Err(LexError::NoViableAlt);
                    }
                    Err(e) => return Err(e),
                };
                if self.la(1) == EOF {
                    self.hit_eof = true;
                }
                if self.ty == INVALID_TYPE {
                    self.ty = ttype;
                }
                if self.ty == SKIP {
                    continue 'outer;
                }
                if self.ty != MORE {
                    break;
                }
            }
            if self.token.is_none() {
                let t = Token {
                    ty: self.ty,
                    channel: self.channel,
                    start: self.token_start_char_index as i32,
                    stop: self.index as i32 - 1,
                    line: self.token_start_line,
                    column: self.token_start_col,
                    text: self.text.clone(),
                };
                self.emit(t);
            }
            return Ok(self.token.clone().unwrap_or(Token {
                ty: EOF,
                channel: DEFAULT_CHANNEL,
                start: 0,
                stop: -1,
                line: 0,
                column: 0,
                text: None,
            }));
        }
    }

    fn emit_eof(&mut self) -> Token {
        let t = Token {
            ty: EOF,
            channel: DEFAULT_CHANNEL,
            start: self.index as i32,
            stop: self.index as i32 - 1,
            line: self.line,
            column: self.char_pos,
            text: None,
        };
        self.emit(t.clone());
        t
    }

    /// `GroovyLexer.emit(Token)`.
    fn emit(&mut self, t: Token) {
        self.token_index += 1;
        if t.channel == DEFAULT_CHANNEL {
            self.last_token_type = t.ty;
        }
        if t.ty == self.types.rollback_one {
            self.rollback_one_char();
        }
        self.token = Some(t);
    }

    /// `GroovyLangLexer.rollbackOneChar`: back to the token start, so the character is read again.
    fn rollback_one_char(&mut self) {
        let index = self.token_start_char_index as i64 - 1;
        self.seek(index.max(0) as usize);
        self.line = self.token_start_line;
        self.char_pos = self.token_start_col - 1;
        // consume() can only fail at EOF, which the token start never is.
        let _ = self.consume();
    }

    fn notify_no_viable_alt(&mut self) {
        let text = self.text_of(self.token_start_char_index as i64, self.index as i64);
        let mut display = String::new();
        for unit in text.encode_utf16() {
            match unit {
                0x0A => display.push_str("\\n"),
                0x09 => display.push_str("\\t"),
                0x0D => display.push_str("\\r"),
                _ => display.push_str(&String::from_utf16_lossy(&[unit])),
            }
        }
        if self.listening {
            self.errors.push((
                self.token_start_line,
                self.token_start_col + 1,
                format!("token recognition error at: '{display}'"),
            ));
        }
    }

    // ---- GroovyLexer members ----

    fn is_regex_allowed(&self) -> bool {
        !self.types.regex_check.contains(&self.last_token_type)
    }

    fn is_inside_parens(&self) -> bool {
        match self.parens.last() {
            None => false,
            Some((text, last)) => {
                (text == "(" && *last != self.types.try_) || text == "[" || text == "?["
            }
        }
    }

    fn enter_paren(&mut self) {
        let text = self.get_text();
        self.parens.push((text, self.last_token_type));
    }

    fn exit_paren(&mut self) {
        self.parens.pop();
    }

    fn ignore_token_inside_parens(&mut self) {
        if self.is_inside_parens() {
            self.channel = HIDDEN;
        }
    }

    /// `SemanticPredicates.isFollowedByWhiteSpaces`.
    fn is_followed_by_white_spaces(&self) -> bool {
        let mut i = 1;
        loop {
            let c = self.la(i);
            if c == '\r' as i32 || c == '\n' as i32 || c == EOF {
                return true;
            }
            // `\S` on `String.valueOf((char) c)`
            let ch = c & 0xFFFF;
            if ![0x20, 0x09, 0x0A, 0x0B, 0x0C, 0x0D].contains(&ch) {
                return false;
            }
            i += 1;
        }
    }

    fn ignore_multi_line_comment_conditionally(&mut self) {
        if !self.is_inside_parens() && self.is_followed_by_white_spaces() {
            return;
        }
        self.channel = HIDDEN;
    }

    /// `SemanticPredicates.isFollowedByJavaLetterInGString`.
    fn is_followed_by_java_letter_in_gstring(&self) -> bool {
        let c1 = self.la(1);
        if c1 == '$' as i32 {
            return false;
        }
        let ch1 = c1 & 0xFFFF; // (char) c1
        let letter_or_curly = matches!(ch1, 0x61..=0x7A | 0x41..=0x5A | 0x5F | 0x7B);
        if letter_or_curly {
            return true;
        }
        let non_surrogate = !(0..=0x7F).contains(&ch1) && !(0xD800..=0xDBFF).contains(&ch1);
        if non_surrogate && chars::is_java_identifier_part(c1) {
            return true;
        }
        let ch2 = self.la(2) & 0xFFFF;
        (0xD800..=0xDBFF).contains(&ch1)
            && (0xDC00..=0xDFFF).contains(&ch2)
            && chars::is_java_identifier_part(chars::to_code_point(ch1, ch2))
    }

    fn is_followed_by(&self, set: &[char]) -> bool {
        let c1 = self.la(1);
        set.iter().any(|&c| c as i32 == c1)
    }

    fn tdq_not_end(&self, q: i32) -> bool {
        self.la(1) != q
            || self.la(2) != q
            || (self.la(3) == q && (self.la(4) != q || self.la(5) != q))
    }

    /// `GroovyLexer.sempred`, by predicate index (in grammar order).
    fn sempred(&self, pred: i32) -> bool {
        let la = |i| self.la(i);
        match pred {
            0 | 1 => self.is_regex_allowed() && la(1) != '*' as i32,
            2..=5 => self.is_followed_by_java_letter_in_gstring(),
            6 => self.tdq_not_end('"' as i32),
            7 => self.tdq_not_end('\'' as i32),
            8 | 12 => !self.is_followed_by_java_letter_in_gstring(),
            9 => la(-4) != '$' as i32,
            10 | 11 => la(1) != '$' as i32,
            13 => self.is_followed_by(&[' ', '\t', '\r', '\n']),
            14 => self.is_followed_by(&[' ', '\t', '\r', '\n', '[', '(', '{']),
            15 => chars::is_upper_case(la(-1)),
            16 => {
                chars::is_java_identifier_start(la(-1)) && !chars::is_identifier_ignorable(la(-1))
            }
            17 => chars::is_java_identifier_start(chars::to_code_point(la(-2), la(-1))),
            18 | 21 => la(-1) != '$' as i32,
            19 => chars::is_java_identifier_part(la(-1)) && !chars::is_identifier_ignorable(la(-1)),
            20 => chars::is_java_identifier_part(chars::to_code_point(la(-2), la(-1))),
            _ => true,
        }
    }

    /// `SyntaxErrorReportable.require`: a `GroovySyntaxError` at the lexer's current position.
    fn require(
        &self,
        condition: bool,
        msg: &str,
        offset: i32,
        attach: bool,
    ) -> Result<(), LexError> {
        if condition {
            return Ok(());
        }
        let line = self.line;
        let column = self.char_pos + 1 + offset;
        let position = if attach && line != -1 && column != -1 {
            format!(" @ line {line}, column {column}")
        } else {
            String::new()
        };
        Err(LexError::Syntax {
            message: format!("{msg}{position}"),
            line,
            column,
        })
    }

    /// `GroovyLexer.action`, by action index (in grammar order).
    fn action(&mut self, action: i32) -> Result<(), LexError> {
        let underscore = "Number ending with underscores is invalid";
        match action {
            0 | 6 | 7 | 9 | 11 => self.enter_paren(),
            8 | 10 | 12 => self.exit_paren(),
            1 => {
                let read = self.la(-1);
                if self.la(1) == EOF && (read == '"' as i32 || read == '/' as i32) {
                    self.ty = self.types.gstring_end;
                } else {
                    self.channel = HIDDEN;
                }
            }
            2 | 5 => self.require(self.error_ignored, underscore, -1, true)?,
            3 => self.invalid_digit_count += 1,
            4 => self.require(
                self.error_ignored,
                "Invalid octal number",
                -(self.invalid_digit_count + 1),
                true,
            )?,
            13 | 15 => self.ignore_token_inside_parens(),
            14 => self.ignore_multi_line_comment_conditionally(),
            16 => self.require(
                self.error_ignored || self.token_index == 0,
                "Shebang comment should appear at the first line",
                -2,
                true,
            )?,
            17 => {
                let text = self.get_text().replace('\'', "\\'");
                self.require(
                    self.error_ignored,
                    &format!("Unexpected character: '{text}'"),
                    -1,
                    false,
                )?;
            }
            _ => {}
        }
        Ok(())
    }
}

/// `LexerActionExecutor.fixOffsetBeforeMatch`.
fn fix_offset(exec: &Rc<Vec<ExecAction>>, atn: &Atn, offset: i32) -> Rc<Vec<ExecAction>> {
    let needs = exec.iter().any(|a| {
        matches!(a, ExecAction::Plain(i) if matches!(atn.lexer_actions[*i], LexerAction::Custom { .. }))
    });
    if !needs {
        return exec.clone();
    }
    Rc::new(
        exec.iter()
            .map(|a| match a {
                ExecAction::Plain(i)
                    if matches!(atn.lexer_actions[*i], LexerAction::Custom { .. }) =>
                {
                    ExecAction::Indexed(offset, *i)
                }
                other => other.clone(),
            })
            .collect(),
    )
}
