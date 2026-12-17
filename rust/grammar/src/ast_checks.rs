//! Milestone 5f: the syntax errors Groovy's `AstBuilder` throws while it turns the parse tree
//! into the AST (`createParsingFailedException`), for the checks ported so far.
//!
//! The walk visits the parse tree in source order, as `AstBuilder`'s visitors do, and stops at
//! the first error, as the thrown `CompilationFailedException` stops `buildAST`. What the checks
//! ask of the AST (a variable, a property, a binary or a method call expression) is read from the
//! context classes the parse tree has.
//!
//! Ported: command expressions (`visitCommandExpression`, `validateInvalidMethodDefinition`),
//! assignments (`visitAssignmentExprAlt`), `try` without `catch` or `finally`, `break`,
//! `continue` and `return` where they are not allowed, and (in `decl`) class declaration
//! headers, modifiers (`ModifierManager`), method declarations and parameter lists. The others
//! are listed in rust/MAP.md.

mod decl;
mod exprs;

use crate::chars;
use crate::errors::SyntaxError;
use crate::parser::{Child, CtxId, Parser};

/// The AST class an expression becomes, as far as the checks ask.
#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Variable {
        text: String,
        builtin: bool,
    },
    Property,
    /// A `BinaryExpression` with `[` (indexing).
    Index,
    Binary,
    /// A method call; for its last argument, whether it is a closure with an implicit parameter.
    MethodCall {
        last_closure_implicit: bool,
    },
    Other,
}

struct Checker<'a, 'g> {
    p: &'a Parser<'g>,
    loops: i32,
    switches: i32,
    arrays: i32,
    /// `switchExpressionRuleContextStack`: the innermost loop, switch, switch expression,
    /// closure or lambda.
    stack: Vec<&'static str>,
    /// The classes being visited, innermost last.
    classes: Vec<decl::ClassInfo>,
    /// `numberFormatError`: a number literal Groovy could not parse, reported after the walk.
    number_error: Option<SyntaxError>,
    /// Errors `AstBuilder` collects without stopping (`createParsingFailedException` not thrown).
    collected: Vec<SyntaxError>,
}

/// What `AstBuilder`'s checks found: the errors it collected in order, and whether one stopped it
/// (then there is no AST).
pub struct Checked {
    pub errors: Vec<SyntaxError>,
    pub stopped: bool,
}

type Thrown = SyntaxError;

/// The errors `AstBuilder` reports for the parse tree rooted at `root`.
pub fn check(p: &Parser, root: CtxId) -> Checked {
    let mut c = Checker {
        p,
        loops: 0,
        switches: 0,
        arrays: 0,
        stack: Vec::new(),
        classes: Vec::new(),
        number_error: None,
        collected: Vec::new(),
    };
    let thrown = match c.visit(root) {
        Err(e) => Some(e),
        Ok(()) => c.number_error.take(),
    };
    let stopped = thrown.is_some();
    let mut errors = std::mem::take(&mut c.collected);
    errors.extend(thrown);
    Checked { errors, stopped }
}

impl Checker<'_, '_> {
    fn rule(&self, c: CtxId) -> &str {
        &self.p.info.rule_names[self.p.ctxs[c].rule]
    }

    fn class(&self, c: CtxId) -> &str {
        &self.p.ctxs[c].class
    }

    fn child_ctxs(&self, c: CtxId) -> Vec<CtxId> {
        self.p.ctxs[c]
            .children
            .iter()
            .filter_map(|ch| match ch {
                Child::Ctx(x) => Some(*x),
                Child::Token(_) => None,
            })
            .collect()
    }

    fn child_tokens(&self, c: CtxId) -> Vec<i32> {
        self.p.ctxs[c]
            .children
            .iter()
            .filter_map(|ch| match ch {
                Child::Token(t) => Some(self.p.tokens.get(*t).ty),
                Child::Ctx(_) => None,
            })
            .collect()
    }

    fn find_rule(&self, c: CtxId, rule: &str) -> Option<CtxId> {
        self.child_ctxs(c)
            .into_iter()
            .find(|&x| self.rule(x) == rule)
    }

    fn first_token(&self, c: CtxId) -> Option<usize> {
        self.p.ctxs[c].children.iter().find_map(|ch| match ch {
            Child::Token(t) => Some(*t),
            Child::Ctx(x) => self.first_token(*x),
        })
    }

    fn last_token(&self, c: CtxId) -> Option<usize> {
        self.p.ctxs[c]
            .children
            .iter()
            .rev()
            .find_map(|ch| match ch {
                Child::Token(t) => Some(*t),
                Child::Ctx(x) => self.last_token(*x),
            })
    }

    fn text_len(&self, t: usize) -> i32 {
        let tok = self.p.tokens.get(t);
        self.p.tokens.lexer.token_text(tok).encode_utf16().count() as i32
    }

    /// `createParsingFailedException(msg, ctx)`: from the start token to the end of the stop
    /// token's text.
    fn at_ctx(&self, msg: &str, c: CtxId) -> Thrown {
        let start = self.first_token(c).map(|t| self.p.tokens.get(t));
        let stop = self.last_token(c);
        let (line, column) = start.map_or((-1, -1), |t| (t.line, t.column + 1));
        let (last_line, last_column) = stop.map_or((-1, -1), |t| {
            let tok = self.p.tokens.get(t);
            (tok.line, tok.column + 1 + self.text_len(t))
        });
        error(msg, line, column, last_line, last_column)
    }

    /// `PositionConfigureUtils.endPosition`: an AST node's end, which follows newlines in the
    /// stop token.
    fn end_position(&self, t: usize) -> (i32, i32) {
        let tok = self.p.tokens.get(t);
        let text = self.p.tokens.lexer.token_text(tok);
        let units: Vec<u16> = text.encode_utf16().collect();
        let newlines = units.iter().filter(|&&u| u == u16::from(b'\n')).count() as i32;
        if newlines == 0 {
            (tok.line, tok.column + 1 + units.len() as i32)
        } else {
            let last = units
                .iter()
                .rposition(|&u| u == u16::from(b'\n'))
                .unwrap_or(0) as i32;
            (tok.line + newlines, units.len() as i32 - last)
        }
    }

    fn original_text(&self, c: CtxId) -> String {
        match (self.first_token(c), self.last_token(c)) {
            (Some(a), Some(b)) => self.p.tokens.lexer.text_of(
                i64::from(self.p.tokens.get(a).start),
                i64::from(self.p.tokens.get(b).stop),
            ),
            _ => String::new(),
        }
    }

    fn ty(&self, name: &str) -> i32 {
        self.p.ty(name)
    }

    // ---- the walk ----

    fn visit_children(&mut self, c: CtxId) -> Result<(), Thrown> {
        for x in self.child_ctxs(c) {
            self.visit(x)?;
        }
        Ok(())
    }

    fn scoped(&mut self, c: CtxId, kind: &'static str) -> Result<(), Thrown> {
        self.stack.push(kind);
        let r = self.visit_children(c);
        self.stack.pop();
        r
    }

    fn in_switch_expression(&self) -> bool {
        self.stack.last() == Some(&"switchExpression")
    }

    fn visit(&mut self, c: CtxId) -> Result<(), Thrown> {
        let class = self.class(c).to_owned();
        match class.as_str() {
            "LoopStmtAlt" => {
                self.loops += 1;
                let r = self.scoped(c, "loop");
                self.loops -= 1;
                return r;
            }
            "ReturnStmtAlt" if self.in_switch_expression() => {
                return Err(self.at_ctx("switch expression does not support `return`", c));
            }
            "AssignmentExprAlt" => return self.assignment(c),
            "EnhancedArgumentListInPar" => return self.argument_list(c),
            "IntegerLiteralAlt" => return self.number_literal(c, false),
            "FloatingPointLiteralAlt" => return self.number_literal(c, true),
            "UnaryAddExprAlt" => return self.unary_add(c),
            "CastExprAlt" => return self.cast(c),
            "RelationalExprAlt" if self.child_tokens(c).contains(&self.ty("AS")) => {
                return self.cast(c);
            }
            _ => {}
        }
        match self.rule(c) {
            "switchStatement" => self.switch_statement(c),
            "switchExpression" => self.switch_expression(c),
            "arguments" => self.arguments(c),
            "list" => self.list(c),
            "expressionListElement" => self.expression_list_element(c),
            "creator" => self.creator(c),
            "type" => self.type_(c),
            "pathExpression" => self.path_expression(c),
            "resource" => self.resource(c),
            "assertStatement" => self.assert_statement(c),
            "closure" => self.scoped(c, "closure"),
            "standardLambdaExpression" => self.scoped(c, "lambda"),
            "arrayInitializer" => {
                self.arrays += 1;
                let r = self.visit_children(c);
                self.arrays -= 1;
                r
            }
            "breakStatement" => {
                if self.loops == 0 && self.switches == 0 {
                    return Err(self.at_ctx(
                        "break statement is only allowed inside loops or switches",
                        c,
                    ));
                }
                if self.in_switch_expression() {
                    return Err(self.at_ctx("switch expression does not support `break`", c));
                }
                self.visit_children(c)
            }
            "continueStatement" => {
                if self.loops == 0 {
                    return Err(self.at_ctx("continue statement is only allowed inside loops", c));
                }
                if self.in_switch_expression() {
                    return Err(self.at_ctx("switch expression does not support `continue`", c));
                }
                self.visit_children(c)
            }
            "tryCatchStatement" => {
                let found = ["resources", "catchClause", "finallyBlock"]
                    .iter()
                    .any(|r| self.find_rule(c, r).is_some());
                if !found {
                    return Err(self.at_ctx(
                        "Either a catch or finally clause or both is required for a try-catch-finally statement",
                        c,
                    ));
                }
                // visitTryCatchStatement's order: block, finally, resources, catches
                for rule in ["block", "finallyBlock", "resources"] {
                    if let Some(x) = self.find_rule(c, rule) {
                        self.visit(x)?;
                    }
                }
                for x in self.child_ctxs(c) {
                    if self.rule(x) == "catchClause" {
                        self.visit(x)?;
                    }
                }
                Ok(())
            }
            "commandExpression" => self.command_expression(c),
            "typeDeclaration" | "memberDeclaration" => self.declaration(c),
            "methodDeclaration" => self.method_declaration(c),
            "formalParameterList" => self.formal_parameter_list(c),
            "variableDeclaration" => self.variable_declaration(c),
            "anonymousInnerClassDeclaration" => self.anonymous_class(c),
            _ => self.visit_children(c),
        }
    }

    /// `visitCommandExpression`.
    fn command_expression(&mut self, c: CtxId) -> Result<(), Thrown> {
        let children = self.child_ctxs(c);
        let args = children
            .iter()
            .copied()
            .find(|&x| self.class(x) == "EnhancedArgumentListInPar");
        let has_command_argument = children.iter().any(|&x| self.rule(x) == "commandArgument");
        let calls = args.is_some() || has_command_argument;
        if calls && self.arrays > 0 {
            return Err(self.at_ctx(
                "Command chain expression can not be used in array initializer",
                c,
            ));
        }
        let Some(&expr) = children.first() else {
            return Ok(());
        };
        self.visit(expr)?;
        let (base, parens) = self.classify(expr);
        if calls && parens == 0 && base == Expr::Binary {
            let text = self.original_text(expr);
            return Err(self.at_ctx(&format!("Unexpected input: '{text}'"), expr));
        }
        if let Some(a) = args {
            self.visit(a)?;
            if parens == 0 {
                self.validate_invalid_method_definition(expr, &base, a)?;
            }
        }
        for &x in children.iter().skip(1) {
            if Some(x) != args {
                self.visit(x)?;
            }
        }
        Ok(())
    }

    /// `validateInvalidMethodDefinition`: `void m() {}` or `String m() {}` as a statement.
    fn validate_invalid_method_definition(
        &self,
        expr: CtxId,
        base: &Expr,
        args: CtxId,
    ) -> Result<(), Thrown> {
        let Expr::Variable { text, builtin } = base else {
            return Ok(());
        };
        let upper = text
            .chars()
            .next()
            .is_some_and(|ch| chars::is_upper_case(ch as i32));
        if !(*builtin || upper) {
            return Ok(());
        }
        let elements = self.child_ctxs(args);
        if elements.len() != 1 {
            return Ok(());
        }
        let Some(arg) = self.element_expression(elements[0]) else {
            return Ok(());
        };
        if self.classify(arg).0
            != (Expr::MethodCall {
                last_closure_implicit: true,
            })
        {
            return Ok(());
        }
        let start = self.first_token(expr).map(|t| self.p.tokens.get(t));
        let (line, column) = start.map_or((-1, -1), |t| (t.line, t.column + 1));
        let (last_line, last_column) = self
            .last_token(arg)
            .map_or((-1, -1), |t| self.end_position(t));
        Err(error(
            "Method definition not expected here",
            line,
            column,
            last_line,
            last_column,
        ))
    }

    /// The expression of an argument list element, if it is a plain one (not spread, named or
    /// a lambda).
    fn element_expression(&self, c: CtxId) -> Option<CtxId> {
        if self.p.ctxs[c].rule == self.p.info.expression_rule {
            return Some(c);
        }
        match self.rule(c) {
            "enhancedArgumentListElement" | "firstArgumentListElement" | "argumentListElement" => {
                let kids = self.child_ctxs(c);
                (kids.len() == 1)
                    .then(|| kids[0])
                    .and_then(|k| self.element_expression(k))
            }
            "expressionListElement" if self.child_tokens(c).is_empty() => self
                .child_ctxs(c)
                .first()
                .and_then(|&k| self.element_expression(k)),
            _ => None,
        }
    }

    /// `visitAssignmentExprAlt`.
    fn assignment(&mut self, c: CtxId) -> Result<(), Thrown> {
        let children = self.child_ctxs(c);
        let Some(&left) = children.first() else {
            return Ok(());
        };
        self.visit(left)?;
        let (kind, parens) = self.classify(left);
        let is_variable = matches!(kind, Expr::Variable { .. });
        if is_variable && parens > 0 {
            if parens > 1 {
                return Err(self.at_ctx(
                    "Nested parenthesis is not allowed in multiple assignment, e.g. ((a)) = b",
                    c,
                ));
            }
        } else if !((is_variable && parens == 0) || kind == Expr::Property || kind == Expr::Index) {
            return Err(self.at_ctx(
                "The LHS of an assignment should be a variable or a field accessing expression",
                c,
            ));
        }
        for &x in children.iter().skip(1) {
            self.visit(x)?;
        }
        Ok(())
    }

    // ---- what an expression becomes ----

    /// The AST class of an `expression` context and how many parentheses enclose it.
    fn classify(&self, c: CtxId) -> (Expr, i32) {
        let class = self.class(c);
        match class {
            "PostfixExprAlt" => {
                let Some(postfix) = self.child_ctxs(c).first().copied() else {
                    return (Expr::Other, 0);
                };
                if !self.child_tokens(postfix).is_empty() {
                    return (Expr::Other, 0); // x++ / x--
                }
                match self.child_ctxs(postfix).first() {
                    Some(&path) => self.classify_path(path),
                    None => (Expr::Other, 0),
                }
            }
            "PowerExprAlt"
            | "MultiplicativeExprAlt"
            | "AdditiveExprAlt"
            | "EqualityExprAlt"
            | "RegexExprAlt"
            | "AndExprAlt"
            | "ExclusiveOrExprAlt"
            | "InclusiveOrExprAlt"
            | "LogicalAndExprAlt"
            | "LogicalOrExprAlt"
            | "AssignmentExprAlt"
            | "MultipleAssignmentExprAlt" => (Expr::Binary, 0),
            "ShiftExprAlt" => {
                let range = [
                    "RANGE_INCLUSIVE",
                    "RANGE_EXCLUSIVE_LEFT",
                    "RANGE_EXCLUSIVE_RIGHT",
                    "RANGE_EXCLUSIVE_FULL",
                ]
                .iter()
                .any(|n| self.child_tokens(c).contains(&self.ty(n)));
                (if range { Expr::Other } else { Expr::Binary }, 0)
            }
            "RelationalExprAlt" => {
                let cast = self.child_tokens(c).contains(&self.ty("AS"));
                (if cast { Expr::Other } else { Expr::Binary }, 0)
            }
            _ => (Expr::Other, 0),
        }
    }

    fn classify_path(&self, path: CtxId) -> (Expr, i32) {
        let kids = self.child_ctxs(path);
        let elements: Vec<CtxId> = kids
            .iter()
            .copied()
            .filter(|&k| self.rule(k) == "pathElement")
            .collect();
        let primary = kids.iter().copied().find(|&k| self.rule(k) == "primary");
        let Some(&last) = elements.last() else {
            return match primary {
                Some(p) => self.classify_primary(p),
                None => (Expr::Other, 0),
            };
        };
        let expr = match self.p.ctxs[last].t {
            1 => {
                let toks = self.child_tokens(last);
                if toks.contains(&self.ty("METHOD_POINTER"))
                    || toks.contains(&self.ty("METHOD_REFERENCE"))
                {
                    Expr::Other
                } else {
                    Expr::Property
                }
            }
            2 => {
                let this_or_super = elements.len() == 1
                    && primary
                        .is_some_and(|p| matches!(self.class(p), "ThisPrmrAlt" | "SuperPrmrAlt"));
                if this_or_super {
                    Expr::Other
                } else {
                    Expr::MethodCall {
                        last_closure_implicit: self.arguments_end_with_implicit_closure(last),
                    }
                }
            }
            3 => Expr::MethodCall {
                last_closure_implicit: self
                    .find_rule(last, "closureOrLambdaExpression")
                    .is_some_and(|c| self.is_implicit_closure(c)),
            },
            4 | 5 => Expr::Index,
            _ => Expr::Other,
        };
        (expr, 0)
    }

    fn classify_primary(&self, p: CtxId) -> (Expr, i32) {
        match self.class(p) {
            "IdentifierPrmrAlt" => (
                Expr::Variable {
                    text: self.original_text(p),
                    builtin: false,
                },
                0,
            ),
            "BuiltInTypePrmrAlt" => (
                Expr::Variable {
                    text: self.original_text(p),
                    builtin: true,
                },
                0,
            ),
            "ThisPrmrAlt" | "SuperPrmrAlt" => (
                Expr::Variable {
                    text: self.original_text(p),
                    builtin: false,
                },
                0,
            ),
            "ParenPrmrAlt" => {
                // parExpression > expressionInPar > enhancedStatementExpression >
                // statementExpression (CommandExprAlt) > commandExpression
                let inner = self.paren_inner(p);
                match inner {
                    Some(e) => {
                        let (x, n) = self.classify(e);
                        (x, n + 1)
                    }
                    None => (Expr::Other, 1),
                }
            }
            _ => (Expr::Other, 0),
        }
    }

    /// The expression inside parentheses, when it is a plain expression (not a command).
    fn paren_inner(&self, p: CtxId) -> Option<CtxId> {
        let mut c = p;
        loop {
            if self.rule(c) == "commandExpression" {
                let kids = self.child_ctxs(c);
                return (kids.len() == 1).then(|| kids[0]);
            }
            let kids = self.child_ctxs(c);
            c = *kids.first()?;
            if self.rule(c) == "standardLambdaExpression" {
                return None;
            }
        }
    }

    fn is_implicit_closure(&self, c: CtxId) -> bool {
        match self.find_rule(c, "closure") {
            Some(cl) => !self.child_tokens(cl).contains(&self.ty("ARROW")),
            None => false,
        }
    }

    fn arguments_end_with_implicit_closure(&self, element: CtxId) -> bool {
        let Some(args) = self.find_rule(element, "arguments") else {
            return false;
        };
        let Some(list) = self
            .child_ctxs(args)
            .into_iter()
            .find(|&x| self.class(x) == "EnhancedArgumentListInPar")
        else {
            return false;
        };
        let Some(&last) = self.child_ctxs(list).last() else {
            return false;
        };
        let Some(e) = self.element_expression(last) else {
            return false;
        };
        // a closure literal: PostfixExprAlt > postfixExpression > pathExpression > primary
        if self.class(e) != "PostfixExprAlt" {
            return false;
        }
        let path = self
            .child_ctxs(e)
            .first()
            .and_then(|&pf| self.child_ctxs(pf).first().copied());
        let Some(path) = path else {
            return false;
        };
        let kids = self.child_ctxs(path);
        kids.len() == 1
            && self.class(kids[0]) == "ClosureOrLambdaExpressionPrmrAlt"
            && self
                .child_ctxs(kids[0])
                .first()
                .is_some_and(|&c| self.is_implicit_closure(c))
    }
}

pub(crate) fn error(
    msg: &str,
    line: i32,
    column: i32,
    last_line: i32,
    last_column: i32,
) -> SyntaxError {
    SyntaxError {
        message: format!("{msg} @ line {line}, column {column}."),
        line,
        column,
        last_line,
        last_column,
        fatal: false,
    }
}
