//! `AstBuilder`'s expression and statement checks: arguments (`Expression expected`, duplicate
//! named arguments, named arguments on an inner class creation), list literals, spread in `for`
//! headers, array creation dimensions, `void` types, primitive type names called as methods,
//! number literals out of range, and the branches of `switch` statements and expressions.

use std::cmp::Ordering;

use super::{Checker, Thrown, error};
use crate::parser::{Child, CtxId};

const PRIMITIVES: [&str; 8] = [
    "boolean", "char", "byte", "short", "int", "long", "float", "double",
];

/// A statement of a switch's statement list: a case, or a default branch with its node.
enum Branch {
    Case,
    Default(Thrown),
}

impl Checker<'_, '_> {
    fn has_class_child(&self, c: CtxId, class: &str) -> Option<CtxId> {
        self.child_ctxs(c)
            .into_iter()
            .find(|&x| self.class(x) == class)
    }

    /// `visitArguments`.
    pub(super) fn arguments(&mut self, c: CtxId) -> Result<(), Thrown> {
        if let Some(comma) = self.token_of(c, "COMMA")
            && self
                .has_class_child(c, "EnhancedArgumentListInPar")
                .is_none()
        {
            return Err(self.at_token("Expression expected", comma));
        }
        self.visit_children(c)
    }

    /// The label of a named argument, unless it is in parentheses (`(a): 1`).
    fn named_key(&self, element: CtxId) -> Option<Option<String>> {
        let entry = self.descend(element, &["namedPropertyArg", "namedArg", "mapEntry"])?;
        let Some(label) = self.child_ctxs(entry).into_iter().next() else {
            return Some(None);
        };
        if !matches!(
            self.rule(label),
            "namedPropertyArgLabel" | "namedArgLabel" | "mapEntryLabel"
        ) {
            return Some(None); // `*: map`
        }
        if self.contains_class(label, "ParenPrmrAlt") {
            return Some(None);
        }
        let text = self.ctx_text(label);
        let unquoted = ['\'', '"']
            .iter()
            .any(|q| text.len() >= 2 && text.starts_with(*q) && text.ends_with(*q));
        Some(Some(if unquoted {
            text[1..text.len() - 1].to_owned()
        } else {
            text
        }))
    }

    /// The first context with one of `rules` on a chain of single children.
    fn descend(&self, mut c: CtxId, rules: &[&str]) -> Option<CtxId> {
        loop {
            if rules.contains(&self.rule(c)) {
                return Some(c);
            }
            let kids = self.child_ctxs(c);
            if kids.len() != 1 {
                return None;
            }
            c = kids[0];
        }
    }

    fn contains_class(&self, c: CtxId, class: &str) -> bool {
        self.class(c) == class
            || self
                .child_ctxs(c)
                .into_iter()
                .any(|x| self.contains_class(x, class))
    }

    /// `visitEnhancedArgumentListInPar` with `validateDuplicatedNamedParameter`.
    pub(super) fn argument_list(&mut self, c: CtxId) -> Result<(), Thrown> {
        let mut keys: Vec<String> = Vec::new();
        for e in self.child_ctxs(c) {
            self.visit(e)?;
            if let Some(key) = self.named_key(e) {
                if let Some(k) = &key
                    && keys.contains(k)
                {
                    return Err(self.at_node(&format!("Duplicated named parameter '{k}' found"), e));
                }
                keys.push(key.unwrap_or_default());
            }
        }
        Ok(())
    }

    /// `visitList`.
    pub(super) fn list(&mut self, c: CtxId) -> Result<(), Thrown> {
        if let Some(comma) = self.token_of(c, "COMMA")
            && self.find_rule(c, "expressionList").is_none()
        {
            return Err(self.at_token(
                "Empty list constructor should not contain any comma(,)",
                comma,
            ));
        }
        self.visit_children(c)
    }

    /// `visitExpressionListElement`: spread is not allowed in `for` headers.
    pub(super) fn expression_list_element(&mut self, c: CtxId) -> Result<(), Thrown> {
        self.visit_children(c)?;
        if self.command_call_in_list(c) {
            return Err(self.at_ctx("Invalid method declaration", c));
        }
        if let Some(mul) = self.token_of(c, "MUL") {
            let in_for = self.p.ctxs[c]
                .parent
                .filter(|&l| self.rule(l) == "expressionList")
                .and_then(|l| self.p.ctxs[l].parent)
                .is_some_and(|f| matches!(self.rule(f), "forInit" | "forUpdate"));
            if in_for {
                return Err(self.at_token("spread operator is not allowed here", mul));
            }
        }
        Ok(())
    }

    /// `visitCreator`: named arguments for an inner class created with `outer.new`, and array
    /// dimensions.
    pub(super) fn creator(&mut self, c: CtxId) -> Result<(), Thrown> {
        if let Some(n) = self.find_rule(c, "createdName") {
            self.visit(n)?;
        }
        if let Some(args) = self.find_rule(c, "arguments") {
            self.visit(args)?;
            let enclosing = self.p.ctxs[c]
                .parent
                .is_some_and(|p| self.rule(p) == "pathElement");
            if enclosing && let Some(list) = self.has_class_child(args, "EnhancedArgumentListInPar")
            {
                let elements: Vec<CtxId> = self
                    .child_ctxs(list)
                    .into_iter()
                    .filter(|&e| self.rule(e) != "nls")
                    .collect();
                let all_named =
                    !elements.is_empty() && elements.iter().all(|&e| self.named_key(e).is_some());
                if all_named {
                    return Err(self.at_node(
                        "Creating instance of non-static class does not support named parameters",
                        args,
                    ));
                }
            }
            if let Some(a) = self.find_rule(c, "anonymousInnerClassDeclaration") {
                self.visit(a)?;
            }
            return Ok(());
        }
        let dims: Vec<CtxId> = self
            .child_ctxs(c)
            .into_iter()
            .filter(|&x| self.rule(x) == "dim")
            .collect();
        if dims.is_empty() {
            return self.visit_children(c);
        }
        for &d in &dims {
            self.visit(d)?;
        }
        let lbrack = |d: CtxId| self.token_of(d, "LBRACK");
        let sized = |d: CtxId| {
            self.p.ctxs[d].children.iter().any(|ch| matches!(ch, Child::Ctx(x) if self.p.ctxs[*x].rule == self.p.info.expression_rule))
        };
        let mut invalid = None;
        let mut previous_empty: Option<bool> = None;
        let mut latest = None;
        for &d in &dims {
            if sized(d) {
                if previous_empty == Some(true) {
                    invalid = latest;
                }
                previous_empty = Some(false);
            } else {
                previous_empty = Some(true);
            }
            latest = Some(d);
        }
        let first_sized = dims.iter().copied().find(|&d| sized(d));
        let first_empty = dims.iter().copied().find(|&d| !sized(d));
        if let Some(init) = self.find_rule(c, "arrayInitializer") {
            if let Some(t) = first_sized.and_then(lbrack) {
                return Err(self.at_token("dimension should be empty", t));
            }
            return self.visit(init);
        }
        if let Some(t) = invalid.and_then(lbrack) {
            return Err(self.at_token("dimension cannot be empty", t));
        }
        if first_sized.is_none()
            && let Some(t) = first_empty.and_then(lbrack)
        {
            return Err(self.at_token("dimensions cannot be all empty", t));
        }
        Ok(())
    }

    /// `visitType`: the `void` error alternative.
    pub(super) fn type_(&mut self, c: CtxId) -> Result<(), Thrown> {
        if self.token_of(c, "VOID").is_some() {
            let text = self.ctx_text(c);
            if text == "void" {
                return Err(self.at_ctx("void is not allowed here", c));
            }
            return Err(self.at_ctx(&format!("Unsupported type: {text}"), c));
        }
        self.visit_children(c)
    }

    /// `visitPathExpression`: a primitive type name called as a method (`int(1)`).
    pub(super) fn path_expression(&mut self, c: CtxId) -> Result<(), Thrown> {
        let kids = self.child_ctxs(c);
        let primitive = kids.first().is_some_and(|&p| {
            self.class(p) == "BuiltInTypePrmrAlt" && PRIMITIVES.contains(&self.ctx_text(p).as_str())
        });
        for (i, &k) in kids.iter().enumerate() {
            self.visit(k)?;
            if i == 1 && primitive && self.rule(k) == "pathElement" && self.p.ctxs[k].t == 2 {
                let name = self.ctx_text(kids[0]);
                return Err(self.at_ctx(
                    &format!("Primitive type literal: {name} cannot be used as a method name"),
                    k,
                ));
            }
        }
        Ok(())
    }

    // ---- number literals ----

    /// `visitIntegerLiteralAlt` / `visitFloatingPointLiteralAlt`: a literal Groovy cannot parse
    /// is remembered and reported after the whole tree (`numberFormatError`).
    pub(super) fn number_literal(&mut self, c: CtxId, decimal: bool) -> Result<(), Thrown> {
        let text = self.ctx_text(c);
        let parsed = if decimal {
            parse_decimal(&text)
        } else {
            parse_integer(&text)
        };
        if let Err(msg) = parsed {
            self.number_error = Some(self.at_ctx(&msg, c));
        }
        Ok(())
    }

    /// `visitUnaryAddExprAlt`: `-` before a number literal parses the negative literal.
    pub(super) fn unary_add(&mut self, c: CtxId) -> Result<(), Thrown> {
        self.visit_children(c)?;
        if self.token_of(c, "SUB").is_none() {
            return Ok(());
        }
        let Some(literal) = self
            .child_ctxs(c)
            .first()
            .and_then(|&e| self.plain_number(e))
        else {
            return Ok(());
        };
        let text = format!("-{}", self.ctx_text(literal));
        let parsed = if self.class(literal) == "FloatingPointLiteralAlt" {
            parse_decimal(&text)
        } else {
            parse_integer(&text)
        };
        match parsed {
            Ok(()) => {
                self.number_error = None;
                Ok(())
            }
            Err(msg) => Err(self.at_ctx(&msg, c)),
        }
    }

    /// The number literal an expression is, outside parentheses.
    fn plain_number(&self, e: CtxId) -> Option<CtxId> {
        if self.class(e) != "PostfixExprAlt" {
            return None;
        }
        let postfix = self.child_ctxs(e).into_iter().next()?;
        if !self.child_tokens(postfix).is_empty() {
            return None;
        }
        let path = self.child_ctxs(postfix).into_iter().next()?;
        let kids = self.child_ctxs(path);
        if kids.len() != 1 || self.class(kids[0]) != "LiteralPrmrAlt" {
            return None;
        }
        // the `literal` context carries its alternative's class
        let lit = self.child_ctxs(kids[0]).into_iter().next()?;
        matches!(
            self.class(lit),
            "IntegerLiteralAlt" | "FloatingPointLiteralAlt"
        )
        .then_some(lit)
    }

    // ---- AST text ----

    /// `Expression.getText()` for the shapes the messages print: literals, variables and calls
    /// of a method by name; anything else falls back to its source text.
    pub(super) fn ast_text(&self, e: CtxId) -> String {
        if let Some(path) = self.plain_path(e) {
            let kids = self.child_ctxs(path);
            if kids.len() == 1 {
                let p = kids[0];
                match self.class(p) {
                    "IdentifierPrmrAlt" | "ThisPrmrAlt" | "SuperPrmrAlt" => {
                        return self.ctx_text(p);
                    }
                    "LiteralPrmrAlt" => {
                        if let Some(lit) = self.child_ctxs(p).into_iter().next() {
                            let text = self.ctx_text(lit);
                            return match self.class(lit) {
                                "StringLiteralAlt" => unquote(&text),
                                "IntegerLiteralAlt" if text.chars().all(|c| c.is_ascii_digit()) => {
                                    let t = text.trim_start_matches('0');
                                    if t.is_empty() {
                                        "0".to_owned()
                                    } else {
                                        t.to_owned()
                                    }
                                }
                                _ => text,
                            };
                        }
                    }
                    _ => {}
                }
            }
            if kids.len() == 2
                && self.class(kids[0]) == "IdentifierPrmrAlt"
                && self.p.ctxs[kids[1]].t == 2
            {
                let args: Vec<String> = self
                    .find_rule(kids[1], "arguments")
                    .and_then(|a| self.has_class_child(a, "EnhancedArgumentListInPar"))
                    .map(|l| {
                        self.child_ctxs(l)
                            .into_iter()
                            .filter(|&el| self.rule(el) != "nls")
                            .map(|el| {
                                self.element_expression(el)
                                    .map_or_else(|| self.original_text(el), |x| self.ast_text(x))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                return format!("this.{}({})", self.ctx_text(kids[0]), args.join(", "));
            }
        }
        self.original_text(e)
    }

    /// The path of an expression that is a plain path (no `++`/`--`).
    fn plain_path(&self, e: CtxId) -> Option<CtxId> {
        if self.class(e) != "PostfixExprAlt" {
            return None;
        }
        let postfix = self.child_ctxs(e).into_iter().next()?;
        if !self.child_tokens(postfix).is_empty() {
            return None;
        }
        self.child_ctxs(postfix).into_iter().next()
    }

    // ---- assert ----

    /// `visitAssertStatement`: an assignment as the condition (also in parentheses).
    pub(super) fn assert_statement(&mut self, c: CtxId) -> Result<(), Thrown> {
        let kids = self.child_ctxs(c);
        let Some(&ce) = kids
            .iter()
            .find(|&&x| self.p.ctxs[x].rule == self.p.info.expression_rule)
        else {
            return self.visit_children(c);
        };
        self.visit(ce)?;
        let mut e = ce;
        loop {
            match self.class(e) {
                "AssignmentExprAlt" | "MultipleAssignmentExprAlt"
                    if self.token_of(e, "ASSIGN").is_some() =>
                {
                    return Err(self.at_node(
                        "Assignment expression is not allowed in the assert statement",
                        ce,
                    ));
                }
                "PostfixExprAlt" => {
                    let inner = self.plain_path(e).and_then(|path| {
                        let kids = self.child_ctxs(path);
                        (kids.len() == 1 && self.class(kids[0]) == "ParenPrmrAlt")
                            .then(|| self.paren_inner(kids[0]))
                            .flatten()
                    });
                    match inner {
                        Some(i) => e = i,
                        None => break,
                    }
                }
                _ => break,
            }
        }
        for x in kids.into_iter().filter(|&x| x != ce) {
            self.visit(x)?;
        }
        Ok(())
    }

    // ---- casts, resources, command calls in lists ----

    /// `visitCastExprAlt` / `as`: casting `super` is collected, not thrown.
    pub(super) fn cast(&mut self, c: CtxId) -> Result<(), Thrown> {
        let kids = self.child_ctxs(c);
        let operand = if self.class(c) == "CastExprAlt" {
            kids.iter()
                .copied()
                .find(|&x| self.rule(x) != "castParExpression")
        } else {
            kids.first().copied()
        };
        if self.class(c) == "CastExprAlt" {
            // the operand is visited before the type
            if let Some(o) = operand {
                self.visit(o)?;
            }
            self.check_super_cast(c, operand);
            for x in kids {
                if Some(x) != operand {
                    self.visit(x)?;
                }
            }
            return Ok(());
        }
        if let Some(o) = operand {
            self.visit(o)?;
        }
        self.check_super_cast(c, operand);
        for x in kids.into_iter().skip(1) {
            self.visit(x)?;
        }
        Ok(())
    }

    fn check_super_cast(&mut self, c: CtxId, operand: Option<CtxId>) {
        let Some(o) = operand else {
            return;
        };
        if let (super::Expr::Variable { text, .. }, _) = self.classify(o)
            && text == "super"
        {
            let e = self.at_ctx("Cannot cast or coerce `super`", c);
            self.collected.push(e);
        }
    }

    /// `visitResource`.
    pub(super) fn resource(&mut self, c: CtxId) -> Result<(), Thrown> {
        self.visit_children(c)?;
        if let Some(decl) = self.find_rule(c, "localVariableDeclaration") {
            let count = self
                .find_rule(decl, "variableDeclaration")
                .and_then(|v| self.find_rule(v, "variableDeclarators"))
                .map_or(0, |l| {
                    self.child_ctxs(l)
                        .into_iter()
                        .filter(|&x| self.rule(x) == "variableDeclarator")
                        .count()
                });
            if count > 1 {
                return Err(self.at_ctx("Multi resources can not be declared in one statement", c));
            }
            return Ok(());
        }
        let Some(e) = self
            .child_ctxs(c)
            .into_iter()
            .find(|&x| self.p.ctxs[x].rule == self.p.info.expression_rule)
        else {
            return Ok(());
        };
        let declaration = self.class(e) == "AssignmentExprAlt"
            && self.token_of(e, "ASSIGN").is_some()
            && self
                .child_ctxs(e)
                .first()
                .is_some_and(|&l| matches!(self.classify(l), (super::Expr::Variable { .. }, 0)));
        let access = matches!(self.classify(e).0, super::Expr::Variable { .. });
        if !(declaration || access) {
            return Err(self.at_ctx(
                "Only variable declarations or variable access are allowed to declare resource",
                c,
            ));
        }
        Ok(())
    }

    /// `validateExpressionListElement`: a command call in parentheses whose method name is
    /// capitalized or primitive, like `foo(String a)`.
    fn command_call_in_list(&self, element: CtxId) -> bool {
        let Some(mut e) = self
            .child_ctxs(element)
            .into_iter()
            .find(|&x| self.p.ctxs[x].rule == self.p.info.expression_rule)
        else {
            return false;
        };
        loop {
            let Some(path) = self.plain_path(e) else {
                return false;
            };
            let kids = self.child_ctxs(path);
            if kids.len() != 1 || self.class(kids[0]) != "ParenPrmrAlt" {
                return false;
            }
            // parExpression > expressionInPar > enhancedStatementExpression > statementExpression
            let mut c = kids[0];
            let cmd = loop {
                if self.rule(c) == "commandExpression" {
                    break c;
                }
                match self.child_ctxs(c).into_iter().next() {
                    Some(x) => c = x,
                    None => return false,
                }
            };
            let parts = self.child_ctxs(cmd);
            let has_args = parts
                .iter()
                .any(|&x| self.class(x) == "EnhancedArgumentListInPar");
            let Some(&base) = parts.first() else {
                return false;
            };
            if !has_args {
                if parts.len() == 1 {
                    e = base;
                    continue;
                }
                return false;
            }
            return match self.classify(base) {
                (super::Expr::Variable { text, builtin }, 0) => {
                    let upper = text
                        .chars()
                        .next()
                        .is_some_and(|ch| crate::chars::is_upper_case(ch as i32));
                    upper
                        || (builtin && PRIMITIVES.contains(&text.as_str()))
                        || PRIMITIVES.contains(&text.as_str())
                }
                _ => false,
            };
        }
    }

    // ---- switch ----

    /// `visitSwitchStatement`: one default branch, and last.
    pub(super) fn switch_statement(&mut self, c: CtxId) -> Result<(), Thrown> {
        self.switches += 1;
        self.stack.push("switchStatement");
        let r = self.switch_statement_body(c);
        self.stack.pop();
        self.switches -= 1;
        r
    }

    fn switch_statement_body(&mut self, c: CtxId) -> Result<(), Thrown> {
        let mut branches: Vec<Branch> = Vec::new();
        for g in self.child_ctxs(c) {
            if self.rule(g) != "switchBlockStatementGroup" {
                continue;
            }
            let labels: Vec<CtxId> = self
                .child_ctxs(g)
                .into_iter()
                .filter(|&x| self.rule(x) == "switchLabel")
                .collect();
            let block = self.find_rule(g, "blockStatements");
            for (i, &l) in labels.iter().enumerate() {
                self.visit(l)?;
                if self.token_of(l, "CASE").is_some() {
                    if i == labels.len() - 1
                        && let Some(b) = block
                    {
                        self.visit(b)?;
                    }
                    branches.push(Branch::Case);
                } else {
                    if let Some(b) = block {
                        self.visit(b)?;
                    }
                    let node = block.map_or_else(|| self.at_ctx("", g), |b| self.at_node("", b));
                    branches.push(Branch::Default(node));
                }
            }
        }
        self.check_defaults(
            &branches,
            "a switch must only have one default branch",
            "a default branch must only appear as the last branch of a switch",
        )?;
        if let Some(e) = self.find_rule(c, "expressionInPar") {
            self.visit(e)?;
        }
        Ok(())
    }

    fn check_defaults(&self, branches: &[Branch], two: &str, not_last: &str) -> Result<(), Thrown> {
        let defaults: Vec<&Thrown> = branches
            .iter()
            .filter_map(|b| match b {
                Branch::Default(n) => Some(n),
                Branch::Case => None,
            })
            .collect();
        let relabel =
            |n: &Thrown, msg: &str| error(msg, n.line, n.column, n.last_line, n.last_column);
        if defaults.len() > 1 {
            return Err(relabel(defaults[0], two));
        }
        if let Some(d) = defaults.first()
            && matches!(branches.last(), Some(Branch::Case))
        {
            return Err(relabel(d, not_last));
        }
        Ok(())
    }

    /// `visitSwitchExpression`.
    pub(super) fn switch_expression(&mut self, c: CtxId) -> Result<(), Thrown> {
        self.stack.push("switchExpression");
        let r = self.switch_expression_body(c);
        self.stack.pop();
        r
    }

    fn switch_expression_body(&mut self, c: CtxId) -> Result<(), Thrown> {
        let groups: Vec<CtxId> = self
            .child_ctxs(c)
            .into_iter()
            .filter(|&x| self.rule(x) == "switchBlockStatementExpressionGroup")
            .collect();
        // validateSwitchExpressionLabels: `->` and `:` in a HashMap, "->" first
        let labels: Vec<CtxId> = groups
            .iter()
            .flat_map(|&g| self.child_ctxs(g))
            .filter(|&x| self.rule(x) == "switchExpressionLabel")
            .collect();
        let arrow_ty = self.ty("ARROW");
        let ac = |l: CtxId| -> Option<usize> {
            self.p.ctxs[l]
                .children
                .iter()
                .rev()
                .find_map(|ch| match ch {
                    Child::Token(t) => Some(*t),
                    Child::Ctx(_) => None,
                })
        };
        let is_arrow = |l: CtxId| ac(l).is_some_and(|t| self.p.tokens.get(t).ty == arrow_ty);
        let has_arrow = labels.iter().any(|&l| is_arrow(l));
        let first_colon = labels.iter().copied().find(|&l| !is_arrow(l));
        if has_arrow && let Some(t) = first_colon.and_then(ac) {
            return Err(self.at_token("`->` and `:` cannot be used together", t));
        }
        let mut branches: Vec<Branch> = Vec::new();
        let mut first_arrow: Option<bool> = None;
        let mut any_result = false;
        for &g in &groups {
            let glabels: Vec<CtxId> = self
                .child_ctxs(g)
                .into_iter()
                .filter(|&x| self.rule(x) == "switchExpressionLabel")
                .collect();
            let block = self.find_rule(g, "blockStatements");
            let mut arrows = 0;
            let mut first_case: Option<usize> = None;
            let mut group_arrow = false;
            let mut group_result = false;
            for &l in &glabels {
                self.visit(l)?;
                let arrow = is_arrow(l);
                group_arrow = arrow;
                if arrow {
                    arrows += 1;
                    if arrows > 1
                        && let Some(t) = first_case
                    {
                        return Err(self
                            .at_token("`case ... ->` does not support falling through cases", t));
                    }
                }
                let Some(b) = block else {
                    continue;
                };
                self.visit(b)?;
                let statements: Vec<CtxId> = self
                    .child_ctxs(b)
                    .into_iter()
                    .filter(|&x| self.rule(x) == "blockStatement")
                    .collect();
                if arrow && statements.len() > 1 {
                    return Err(self.at_ctx(
                        &format!(
                            "Expect only 1 statement, but {} statements found",
                            statements.len()
                        ),
                        b,
                    ));
                }
                if !arrow
                    && (self.contains_rule(b, "yieldStatement")
                        || self.contains_class(b, "ThrowStmtAlt"))
                {
                    group_result = true;
                }
                if let Some(case) = self.token_of(l, "CASE") {
                    if first_case.is_none() && branches_empty_in_group(&glabels, l) {
                        first_case = Some(case);
                    }
                    let n = self.find_rule(l, "expressionList").map_or(1, |el| {
                        self.child_ctxs(el)
                            .into_iter()
                            .filter(|&x| self.rule(x) == "expressionListElement")
                            .count()
                    });
                    for _ in 0..n {
                        branches.push(Branch::Case);
                    }
                } else {
                    let node = self.default_node(b, &statements, arrow);
                    branches.push(Branch::Default(node));
                }
            }
            if first_arrow.is_none() {
                first_arrow = Some(group_arrow);
            }
            any_result |= group_result;
        }
        if groups.is_empty() {
            if let Some(t) = self.token_of(c, "LBRACE") {
                return Err(self.at_token("`case` or `default` branches are expected", t));
            }
            return Ok(());
        }
        if first_arrow == Some(false) && !any_result {
            return Err(self.at_ctx("`yield` or `throw` is expected", c));
        }
        self.check_defaults(
            &branches,
            "switch expression should have only one default case, which should appear at last",
            "default case should appear at last",
        )?;
        if let Some(e) = self.find_rule(c, "expressionInPar") {
            self.visit(e)?;
        }
        Ok(())
    }

    fn contains_rule(&self, c: CtxId, rule: &str) -> bool {
        self.rule(c) == rule
            || self
                .child_ctxs(c)
                .into_iter()
                .any(|x| self.contains_rule(x, rule))
    }

    /// Where a switch expression's default branch is: an arrow branch whose statement is not
    /// `yield` or `throw` is placed at that statement (inside a one-statement block), otherwise
    /// at the branch's statements.
    fn default_node(&self, block: CtxId, statements: &[CtxId], arrow: bool) -> Thrown {
        let whole = self.at_node("", block);
        if !arrow {
            return whole;
        }
        let Some(&first) = statements.first() else {
            return whole;
        };
        let Some(mut stmt) = self.find_rule(first, "statement") else {
            return self.at_node("", first);
        };
        if self.class(stmt) == "BlockStmtAlt"
            && let Some(inner) = self.single_block_statement(stmt)
        {
            match self.find_rule(inner, "statement") {
                Some(s) => stmt = s,
                None => return self.at_node("", inner),
            }
        }
        if matches!(self.class(stmt), "YieldStmtAlt" | "ThrowStmtAlt") {
            return whole;
        }
        self.at_node("", stmt)
    }

    /// The only block statement of a `{ ... }` statement.
    fn single_block_statement(&self, stmt: CtxId) -> Option<CtxId> {
        let block = self.find_rule(stmt, "block")?;
        let opt = self.find_rule(block, "blockStatementsOpt")?;
        let list = self.find_rule(opt, "blockStatements")?;
        let items: Vec<CtxId> = self
            .child_ctxs(list)
            .into_iter()
            .filter(|&x| self.rule(x) == "blockStatement")
            .collect();
        (items.len() == 1).then(|| items[0])
    }
}

/// Whether `l` is the first label of its group (`firstLabelHolder` is filled by the group's
/// first label when it is a `case`).
/// A string literal's value (quotes removed, escapes kept).
fn unquote(text: &str) -> String {
    for q in ["'''", "\"\"\"", "'", "\""] {
        if text.len() >= 2 * q.len() && text.starts_with(q) && text.ends_with(q) {
            return text[q.len()..text.len() - q.len()].to_owned();
        }
    }
    text.to_owned()
}

fn branches_empty_in_group(labels: &[CtxId], l: CtxId) -> bool {
    labels.first() == Some(&l)
}

// ---- Numbers.parseInteger / parseDecimal ----

/// `Numbers.parseInteger`: only the range errors of an `i` or `l` suffix (decimal literals).
pub(super) fn parse_integer(text: &str) -> Result<(), String> {
    let mut t: String = text.replace('_', "");
    let mut negative = false;
    if let Some(rest) = t.strip_prefix('-') {
        negative = true;
        t = rest.to_owned();
    } else if let Some(rest) = t.strip_prefix('+') {
        t = rest.to_owned();
    }
    let mut radix = 10;
    if t.len() > 1 && t.starts_with('0') {
        radix = match t.as_bytes()[1] {
            b'x' | b'X' => 16,
            b'b' | b'B' => 2,
            _ => 8,
        };
        if radix != 8 {
            t = t[2..].to_owned();
        }
    }
    let ty = match t.chars().last() {
        Some(c @ ('i' | 'I' | 'l' | 'L' | 'g' | 'G')) => {
            t.pop();
            c.to_ascii_lowercase()
        }
        _ => 'x',
    };
    if radix != 10 || !matches!(ty, 'i' | 'l') {
        return Ok(());
    }
    let digits = t.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let (limit, name) = match (ty, negative) {
        ('i', false) => ("2147483647", "int"),
        ('i', true) => ("2147483648", "int"),
        (_, false) => ("9223372036854775807", "long"),
        (_, true) => ("9223372036854775808", "long"),
    };
    let fits = match digits.len().cmp(&limit.len()) {
        Ordering::Less => true,
        Ordering::Greater => false,
        Ordering::Equal => digits <= limit,
    };
    if fits {
        return Ok(());
    }
    let value = if negative && digits != "0" {
        format!("-{digits}")
    } else {
        digits.to_owned()
    };
    Err(format!(
        "Number of value {value} does not fit in the range of {name}, but {name} was enforced."
    ))
}

/// A decimal number as digits (no leading zeros) and the exponent of its first digit.
fn decimal_parts(s: &str) -> Option<(String, i64)> {
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], s[i + 1..].parse::<i64>().ok()?),
        None => (s, 0),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{int}{frac}");
    if !all.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let lead = all.len() - all.trim_start_matches('0').len();
    let digits = all.trim_start_matches('0').trim_end_matches('0').to_owned();
    if digits.is_empty() {
        return Some((String::new(), 0));
    }
    Some((digits, int.len() as i64 - lead as i64 + exp))
}

fn decimal_cmp(a: &(String, i64), b: &(String, i64)) -> Ordering {
    match (a.0.is_empty(), b.0.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    a.1.cmp(&b.1).then_with(|| {
        let n = a.0.len().max(b.0.len());
        let pa = format!("{:0<n$}", a.0);
        let pb = format!("{:0<n$}", b.0);
        pa.cmp(&pb)
    })
}

/// `Numbers.parseDecimal`: only the range errors of an `f` or `d` suffix.
pub(super) fn parse_decimal(text: &str) -> Result<(), String> {
    let mut t: String = text.replace('_', "");
    let ty = match t.chars().last() {
        Some(c @ ('f' | 'F' | 'd' | 'D' | 'g' | 'G')) => {
            t.pop();
            c.to_ascii_lowercase()
        }
        _ => 'x',
    };
    if t.contains(['x', 'X']) {
        return Err(
            "Character x is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark."
                .to_owned(),
        );
    }
    let max = match ty {
        'f' => "3.4028235E38",
        'd' => "1.7976931348623157E308",
        _ => return Ok(()),
    };
    let magnitude = t.trim_start_matches(['-', '+']);
    let (Some(v), Some(m)) = (decimal_parts(magnitude), decimal_parts(max)) else {
        return Ok(());
    };
    if decimal_cmp(&v, &m) == Ordering::Greater {
        return Err("out of range".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_ranges_like_groovy() {
        assert!(parse_integer("2147483647i").is_ok());
        assert!(parse_integer("2147483648i").is_err());
        assert!(parse_integer("-2147483648i").is_ok());
        assert!(parse_integer("0xFFFFFFFFFFi").is_ok());
        assert!(parse_integer("2147483648").is_ok());
        assert!(parse_decimal("3.4028235E38f").is_ok());
        assert!(parse_decimal("3.4028236E38f").is_err());
        assert!(parse_decimal("1e39").is_ok());
        assert!(parse_decimal("0.5f").is_ok());
    }
}
