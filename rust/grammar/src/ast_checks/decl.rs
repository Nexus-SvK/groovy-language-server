//! The declaration checks of `AstBuilder`: `visitClassDeclaration`'s header checks,
//! `ModifierManager`'s validation, `visitMethodDeclaration` with `validateMethodDeclaration`,
//! and `visitFormalParameterList`'s parameter checks.

use super::{Checker, Thrown, error};
use crate::parser::{Child, CtxId};

/// What the checks need of an enclosing class.
#[derive(Debug, Clone)]
pub(super) struct ClassInfo {
    /// `classDeclaration`'s `t`: 0 class, 1 interface, 2 enum, 3 annotation, 4 trait, 5 record.
    kind: i32,
    /// `CLASS_NAME` (none for anonymous classes).
    name: Option<String>,
    /// `ClassNode.isAbstract()`.
    is_abstract: bool,
    /// `ClassNode.isInterface()`.
    is_interface: bool,
    /// An interface with default methods (`IS_INTERFACE_WITH_DEFAULT_METHODS`).
    defaults: bool,
    /// The record header's parameter names (`RECORD_HEADER`).
    header: Vec<String>,
    /// Fields and properties declared so far, in order.
    fields: Vec<Field>,
}

/// A field (with an access modifier, or in an interface) or a property, as declared.
#[derive(Debug, Clone)]
struct Field {
    name: String,
    property: bool,
    /// The type's name as Groovy compares unresolved types (`java.lang.Object` when dynamic).
    type_name: String,
    has_init: bool,
    is_static: bool,
    /// Where its field node is (`configureAST(fieldNode, ctx, ...)`).
    node: CtxId,
    /// A property whose field was split out (`private int x` and `int x`).
    split: bool,
}

/// A `ModifierNode`.
#[derive(Debug, Clone)]
struct Modifier {
    /// The token type, or -999 for an annotation.
    ty: i32,
    text: String,
    ctx: CtxId,
}

const ANNOTATION: i32 = -999;

impl Checker<'_, '_> {
    pub(super) fn token_text(&self, t: usize) -> String {
        self.p.tokens.lexer.token_text(self.p.tokens.get(t))
    }

    /// `ctx.getText()`: the texts of the tokens under the context.
    pub(super) fn ctx_text(&self, c: CtxId) -> String {
        let mut s = String::new();
        for ch in &self.p.ctxs[c].children {
            match ch {
                Child::Token(t) => s.push_str(&self.token_text(*t)),
                Child::Ctx(x) => s.push_str(&self.ctx_text(*x)),
            }
        }
        s
    }

    /// The child token of type `ty`, if any.
    pub(super) fn token_of(&self, c: CtxId, ty: &str) -> Option<usize> {
        let want = self.ty(ty);
        self.p.ctxs[c].children.iter().find_map(|ch| match ch {
            Child::Token(t) if self.p.tokens.get(*t).ty == want => Some(*t),
            _ => None,
        })
    }

    /// `createParsingFailedException(msg, TerminalNode)`.
    pub(super) fn at_token(&self, msg: &str, t: usize) -> Thrown {
        let tok = self.p.tokens.get(t);
        let len = self.token_text(t).encode_utf16().count() as i32;
        error(
            msg,
            tok.line,
            tok.column + 1,
            tok.line,
            tok.column + 1 + len,
        )
    }

    /// `createParsingFailedException(msg, ASTNode)` for a node configured from `c`.
    pub(super) fn at_node(&self, msg: &str, c: CtxId) -> Thrown {
        let start = self.first_token(c).map(|t| self.p.tokens.get(t));
        let (line, column) = start.map_or((-1, -1), |t| (t.line, t.column + 1));
        let (last_line, last_column) = self
            .last_token(c)
            .map_or((-1, -1), |t| self.end_position(t));
        error(msg, line, column, last_line, last_column)
    }

    /// The modifier nodes under a modifiers context, in order.
    fn modifiers(&self, c: Option<CtxId>) -> Vec<Modifier> {
        let mut out = Vec::new();
        if let Some(c) = c {
            self.collect_modifiers(c, &mut out);
        }
        out
    }

    fn collect_modifiers(&self, c: CtxId, out: &mut Vec<Modifier>) {
        match self.rule(c) {
            "modifier" | "classOrInterfaceModifier" | "variableModifier" => {
                let ty = if self.has_annotation(c) {
                    ANNOTATION
                } else {
                    self.first_token(c).map_or(0, |t| self.p.tokens.get(t).ty)
                };
                out.push(Modifier {
                    ty,
                    text: self.ctx_text(c),
                    ctx: c,
                });
            }
            _ => {
                for x in self.child_ctxs(c) {
                    self.collect_modifiers(x, out);
                }
            }
        }
    }

    fn has_annotation(&self, c: CtxId) -> bool {
        self.rule(c) == "annotation"
            || self
                .child_ctxs(c)
                .into_iter()
                .any(|x| self.has_annotation(x))
    }

    fn has(&self, mods: &[Modifier], ty: &str) -> bool {
        let t = self.ty(ty);
        mods.iter().any(|m| m.ty == t)
    }

    fn get<'m>(&self, mods: &'m [Modifier], ty: &str) -> Option<&'m Modifier> {
        let t = self.ty(ty);
        mods.iter().find(|m| m.ty == t)
    }

    /// `ModifierManager.validate(List<ModifierNode>)`.
    fn validate_modifiers(&self, mods: &[Modifier]) -> Result<(), Thrown> {
        let mut seen: Vec<(i32, &str)> = Vec::new();
        let mut visibility = 0;
        let visible = [self.ty("PUBLIC"), self.ty("PROTECTED"), self.ty("PRIVATE")];
        for m in mods {
            if m.ty != ANNOTATION && seen.contains(&(m.ty, m.text.as_str())) {
                return Err(self.at_node(&format!("Cannot repeat modifier[{}]", m.text), m.ctx));
            }
            seen.push((m.ty, m.text.as_str()));
            if visible.contains(&m.ty) {
                visibility += 1;
                if visibility > 1 {
                    return Err(self.at_node(
                        &format!(
                            "Cannot specify modifier[{}] when access scope has already been defined",
                            m.text
                        ),
                        m.ctx,
                    ));
                }
            }
        }
        Ok(())
    }

    /// `typeDeclaration` (`classOrInterfaceModifiersOpt classDeclaration`) and
    /// `memberDeclaration` (`modifiersOpt classDeclaration`, a method or a field).
    pub(super) fn declaration(&mut self, c: CtxId) -> Result<(), Thrown> {
        if self.member_compact_constructor(c)? {
            return Ok(());
        }
        let kids = self.child_ctxs(c);
        let Some(class) = kids
            .iter()
            .copied()
            .find(|&x| self.rule(x) == "classDeclaration")
        else {
            return self.visit_children(c);
        };
        let holder = kids.iter().copied().find(|&x| {
            matches!(
                self.rule(x),
                "classOrInterfaceModifiersOpt" | "modifiersOpt"
            )
        });
        if let Some(h) = holder {
            self.visit(h)?;
        }
        let mods = self.modifiers(holder);
        self.class_declaration(class, &mods)
    }

    /// `memberDeclaration`: `modifiersOpt compactConstructorDeclaration`.
    fn member_compact_constructor(&mut self, c: CtxId) -> Result<bool, Thrown> {
        let Some(cc) = self.find_rule(c, "compactConstructorDeclaration") else {
            return Ok(false);
        };
        let holder = self.find_rule(c, "modifiersOpt");
        if let Some(h) = holder {
            self.visit(h)?;
        }
        let mods = self.modifiers(holder);
        self.compact_constructor(cc, &mods)?;
        Ok(true)
    }

    /// The `typeList` after the token `kw`, if any.
    fn type_list_after(&self, c: CtxId, kw: &str) -> Option<CtxId> {
        let want = self.ty(kw);
        let mut after = false;
        for ch in &self.p.ctxs[c].children {
            match ch {
                Child::Token(t) => after = self.p.tokens.get(*t).ty == want,
                Child::Ctx(x) if after && self.rule(*x) == "typeList" => return Some(*x),
                Child::Ctx(x) if self.rule(*x) != "nls" => after = false,
                Child::Ctx(_) => {}
            }
        }
        None
    }

    /// `visitClassDeclaration`.
    fn class_declaration(&mut self, c: CtxId, mods: &[Modifier]) -> Result<(), Thrown> {
        let kind = self.p.ctxs[c].t;
        let ident = self.find_rule(c, "identifier");
        let name = ident.map(|i| self.ctx_text(i)).unwrap_or_default();
        if name == "var"
            && let Some(i) = ident
        {
            return Err(self.at_ctx("var cannot be used for type declarations", i));
        }
        let type_params = self.find_rule(c, "typeParameters");
        let extends = self.token_of(c, "EXTENDS");
        let implements = self.token_of(c, "IMPLEMENTS");
        if kind == 3 {
            if let Some(tp) = type_params {
                return Err(self.at_ctx("annotation declaration cannot have type parameters", tp));
            }
            if let Some(t) = extends {
                return Err(
                    self.at_token("No extends clause allowed for annotation declaration", t)
                );
            }
            if let Some(t) = implements {
                return Err(
                    self.at_token("No implements clause allowed for annotation declaration", t)
                );
            }
        }
        if kind == 2 {
            if let Some(tp) = type_params {
                return Err(self.at_ctx("enum declaration cannot have type parameters", tp));
            }
            if let Some(t) = extends {
                return Err(self.at_token("No extends clause allowed for enum declaration", t));
            }
        }
        if kind == 1
            && let Some(t) = implements
        {
            return Err(self.at_token("No implements clause allowed for interface declaration", t));
        }
        self.validate_modifiers(mods)?;
        let final_ = self.get(mods, "FINAL");
        let sealed = self.get(mods, "SEALED");
        let non_sealed = self.get(mods, "NON_SEALED");
        let header = self.find_rule(c, "formalParameters");
        if kind == 5 {
            if header.is_none()
                && let Some(i) = ident
            {
                return Err(self.at_ctx("header declaration of record is expected", i));
            }
            if let Some(t) = extends {
                return Err(self.at_token("No extends clause allowed for record declaration", t));
            }
            if let Some(m) = sealed {
                return Err(self.at_node("`sealed` is not allowed for record declaration", m.ctx));
            }
            if let Some(m) = non_sealed {
                return Err(
                    self.at_node("`non-sealed` is not allowed for record declaration", m.ctx)
                );
            }
        } else if let Some(h) = header {
            return Err(self.at_ctx(
                "header declaration is only allowed for record declaration",
                h,
            ));
        }
        if let (Some(_), Some(n)) = (sealed, non_sealed) {
            return Err(self.at_node(
                "type cannot be defined with both `sealed` and `non-sealed`",
                n.ctx,
            ));
        }
        if let Some(f) = final_
            && (sealed.is_some() || non_sealed.is_some())
        {
            let which = if sealed.is_some() {
                "`sealed`"
            } else {
                "`non-sealed`"
            };
            return Err(self.at_node(
                &format!("type cannot be defined with both {which} and `final`"),
                f.ctx,
            ));
        }
        if (kind == 3 || kind == 2)
            && let Some(m) = sealed.or(non_sealed)
        {
            let what = if kind == 2 {
                "enum"
            } else {
                "annotation definition"
            };
            return Err(self.at_node(
                &format!("modifier `{}` is not allowed for {what}", m.text),
                m.ctx,
            ));
        }
        if sealed.is_none() && self.token_of(c, "PERMITS").is_some() {
            return Err(self.at_ctx(
                "only sealed type declarations should have `permits` clause",
                c,
            ));
        }
        if let Some(tp) = type_params {
            self.visit(tp)?;
        }
        let body = self.find_rule(c, "classBody");
        // an interface's default methods are looked for before its body is visited
        let mut defaults = false;
        if kind == 1
            && let Some(b) = body
        {
            for m in self.body_methods(b) {
                let mm = self.modifiers(self.find_rule(m, "modifiersOpt"));
                self.validate_modifiers(&mm)?;
                defaults |= self.has(&mm, "DEFAULT");
            }
        }
        let scs = self.type_list_after(c, "EXTENDS");
        if let Some(s) = scs {
            self.visit(s)?;
            if (kind == 0 || kind == 4)
                && self
                    .child_ctxs(s)
                    .into_iter()
                    .filter(|&x| self.rule(x) == "type")
                    .count()
                    > 1
                && let Some(t) = extends
            {
                return Err(self.at_token("Cannot extend multiple classes", t));
            }
        }
        for kw in ["IMPLEMENTS", "PERMITS"] {
            if let Some(l) = self.type_list_after(c, kw) {
                self.visit(l)?;
            }
        }
        if let Some(h) = header {
            self.visit(h)?;
        }
        let is_interface = (kind == 1 && !defaults) || kind == 3;
        self.classes.push(ClassInfo {
            kind,
            name: Some(name),
            is_abstract: self.has(mods, "ABSTRACT") || is_interface,
            is_interface,
            defaults: kind == 1 && defaults,
            header: header.map(|h| self.parameter_names(h)).unwrap_or_default(),
            fields: Vec::new(),
        });
        let r = match body {
            Some(b) => self.visit(b),
            None => Ok(()),
        };
        let info = self.classes.pop();
        r?;
        // a record: the first instance field it declares (collected, not thrown)
        if kind == 5
            && let Some(f) = info
                .as_ref()
                .and_then(|i| i.fields.iter().find(|f| !f.is_static))
        {
            let e = self.at_node("Instance field is not allowed in `record`", f.node);
            self.collected.push(e);
        }
        Ok(())
    }

    /// The method declarations directly in a class body.
    fn body_methods(&self, body: CtxId) -> Vec<CtxId> {
        self.child_ctxs(body)
            .into_iter()
            .filter(|&x| self.rule(x) == "classBodyDeclaration")
            .filter_map(|d| self.find_rule(d, "memberDeclaration"))
            .filter_map(|m| self.find_rule(m, "methodDeclaration"))
            .collect()
    }

    pub(super) fn anonymous_class(&mut self, c: CtxId) -> Result<(), Thrown> {
        self.classes.push(ClassInfo {
            kind: 0,
            name: None,
            is_abstract: false,
            is_interface: false,
            defaults: false,
            header: Vec::new(),
            fields: Vec::new(),
        });
        let r = self.visit_children(c);
        self.classes.pop();
        r
    }

    pub(super) fn variable_declaration(&mut self, c: CtxId) -> Result<(), Thrown> {
        let mods = self.modifiers(self.find_rule(c, "modifiers"));
        self.validate_modifiers(&mods)?;
        self.visit_children(c)?;
        let is_field = self.p.ctxs[c]
            .parent
            .is_some_and(|p| self.rule(p) == "fieldDeclaration");
        if is_field && !self.classes.is_empty() {
            self.declare_fields(c, &mods)?;
        }
        Ok(())
    }

    /// The parameter names of a `formalParameters` context.
    fn parameter_names(&self, params: CtxId) -> Vec<String> {
        let Some(list) = self.find_rule(params, "formalParameterList") else {
            return Vec::new();
        };
        self.child_ctxs(list)
            .into_iter()
            .filter(|&x| self.rule(x) == "formalParameter")
            .filter_map(|x| self.find_rule(x, "variableDeclaratorId"))
            .map(|i| self.ctx_text(i))
            .collect()
    }

    /// The name Groovy compares a declared type by: unresolved, without type arguments.
    fn type_name(&self, t: Option<CtxId>) -> String {
        let Some(t) = t else {
            return "java.lang.Object".to_owned();
        };
        let text = self.ctx_text(t);
        let mut out = String::new();
        let mut depth = 0;
        for ch in text.chars() {
            match ch {
                '<' => depth += 1,
                '>' => depth -= 1,
                _ if depth == 0 => out.push(ch),
                _ => {}
            }
        }
        out
    }

    /// `createFieldDeclarationListStatement`: `declareField` / `declareProperty`, with the split
    /// property checks.
    fn declare_fields(&mut self, c: CtxId, mods: &[Modifier]) -> Result<(), Thrown> {
        let Some(class) = self.classes.last() else {
            return Ok(());
        };
        let is_interface = class.is_interface;
        let visible = ["PUBLIC", "PROTECTED", "PRIVATE"]
            .iter()
            .any(|v| self.has(mods, v));
        let is_field = is_interface || visible;
        let is_static = is_interface || self.has(mods, "STATIC");
        let type_name = self.type_name(self.find_rule(c, "type"));
        let Some(list) = self.find_rule(c, "variableDeclarators") else {
            return Ok(());
        };
        let declarators: Vec<CtxId> = self
            .child_ctxs(list)
            .into_iter()
            .filter(|&x| self.rule(x) == "variableDeclarator")
            .collect();
        for (i, d) in declarators.into_iter().enumerate() {
            let name = self
                .find_rule(d, "variableDeclaratorId")
                .map(|x| self.ctx_text(x))
                .unwrap_or_default();
            let has_init = self.find_rule(d, "variableInitializer").is_some();
            let node = if i == 0 { c } else { d };
            let both = format!(
                "The split property definition named '{name}' must not have an initial value for both the field and the property"
            );
            let types = format!(
                "The split property definition named '{name}' must not have different types for the field and the property"
            );
            let fields = &self
                .classes
                .last()
                .map(|k| k.fields.clone())
                .unwrap_or_default();
            if is_field {
                if let Some(p) = fields
                    .iter()
                    .find(|f| f.property && !f.split && f.name == name)
                {
                    if p.has_init && has_init {
                        return Err(self.at_ctx(&both, c));
                    }
                    if p.type_name != type_name {
                        return Err(self.at_ctx(&types, c));
                    }
                    if let Some(k) = self.classes.last_mut()
                        && let Some(f) = k.fields.iter_mut().find(|f| f.property && f.name == name)
                    {
                        f.split = true;
                    }
                    continue;
                }
            } else {
                let has_property = fields.iter().any(|f| f.property && f.name == name);
                if !has_property
                    && let Some(f) = fields.iter().find(|f| !f.property && f.name == name)
                {
                    if f.has_init && has_init {
                        return Err(self.at_ctx(&both, c));
                    }
                    if f.type_name != type_name {
                        return Err(self.at_ctx(&types, c));
                    }
                    if let Some(k) = self.classes.last_mut()
                        && let Some(f) = k.fields.iter_mut().find(|f| !f.property && f.name == name)
                    {
                        f.property = true;
                        f.split = true;
                    }
                    continue;
                }
            }
            if let Some(k) = self.classes.last_mut() {
                k.fields.push(Field {
                    name,
                    property: !is_field,
                    type_name: type_name.clone(),
                    has_init,
                    is_static,
                    node,
                    split: false,
                });
            }
        }
        Ok(())
    }

    /// `visitCompactConstructorDeclaration`.
    fn compact_constructor(&mut self, c: CtxId, mods: &[Modifier]) -> Result<(), Thrown> {
        let class = self.classes.last().cloned();
        if class.as_ref().is_none_or(|k| k.kind != 5) {
            let e = self.at_ctx("Only record can have compact constructor", c);
            self.collected.push(e);
        }
        self.validate_modifiers(mods)?;
        if self.has(mods, "VAR") {
            return Err(self.at_ctx("var cannot be used for compact constructor declaration", c));
        }
        if let Some(n) = self.find_rule(c, "methodName") {
            self.visit(n)?;
            let name = self.method_name(n);
            let class_name = class.as_ref().and_then(|k| k.name.clone());
            if class_name.as_deref() != Some(name.as_str()) {
                let e = self.at_ctx(
                    &format!(
                        "Compact constructor should have the same name as record: {}",
                        class_name.as_deref().unwrap_or("null")
                    ),
                    n,
                );
                self.collected.push(e);
            }
        }
        if let Some(b) = self.find_rule(c, "methodBody") {
            self.visit(b)?;
            let header = class.map(|k| k.header).unwrap_or_default();
            let mut found = Vec::new();
            self.this_properties(b, &header, &mut found);
            for (name, node) in found {
                let e = self.at_node(
                    &format!("Cannot assign a value to final variable '{name}'"),
                    node,
                );
                self.collected.push(e);
            }
        }
        Ok(())
    }

    /// `this.<header parameter>` property expressions under `c`, in order.
    fn this_properties(&self, c: CtxId, header: &[String], out: &mut Vec<(String, CtxId)>) {
        if self.rule(c) == "pathExpression" {
            let kids = self.child_ctxs(c);
            if kids.len() >= 2
                && self.class(kids[0]) == "ThisPrmrAlt"
                && self.p.ctxs[kids[1]].t == 1
                && kids
                    .get(2)
                    .is_none_or(|&n| !matches!(self.p.ctxs[n].t, 2 | 3))
                && self.token_of(kids[1], "DOT").is_some()
                && let Some(part) = self.find_rule(kids[1], "namePart")
            {
                let name = self.ctx_text(part);
                if header.contains(&name) {
                    out.push((name, part));
                }
            }
        }
        for x in self.child_ctxs(c) {
            self.this_properties(x, header, out);
        }
    }

    /// `methodName`: an identifier or a string literal's value.
    fn method_name(&self, c: CtxId) -> String {
        let text = self.ctx_text(c);
        let quoted = ['\'', '"']
            .iter()
            .any(|q| text.starts_with(*q) && text.ends_with(*q) && text.len() >= 2);
        if quoted {
            text[1..text.len() - 1].to_owned()
        } else {
            text
        }
    }

    /// `visitMethodDeclaration` and `validateMethodDeclaration`.
    pub(super) fn method_declaration(&mut self, c: CtxId) -> Result<(), Thrown> {
        let mods_ctx = self.find_rule(c, "modifiersOpt");
        if let Some(m) = mods_ctx {
            self.visit(m)?;
        }
        let mods = self.modifiers(mods_ctx);
        self.validate_modifiers(&mods)?;
        if self.has(&mods, "VAR") {
            return Err(self.at_ctx("var cannot be used for method declarations", c));
        }
        let in_script = self.p.ctxs[c]
            .parent
            .is_some_and(|p| self.rule(p) == "scriptStatement");
        let class = if in_script {
            None
        } else {
            self.classes.last().cloned()
        };
        let ct = class.as_ref().map_or(9, |k| k.kind);
        let name = self
            .find_rule(c, "methodName")
            .map(|n| self.method_name(n))
            .unwrap_or_default();
        let return_type = self.find_rule(c, "returnType");
        if let Some(r) = return_type {
            if ct == 3 && self.token_of(r, "VOID").is_some() {
                return Err(self.at_ctx("annotation method cannot have void return type", r));
            }
            self.visit(r)?;
        }
        for rule in ["formalParameters", "qualifiedClassNameList", "methodBody"] {
            if let Some(x) = self.find_rule(c, rule) {
                self.visit(x)?;
            }
        }
        let body = self.find_rule(c, "methodBody");
        // validateParametersOfMethodDeclaration
        if class.as_ref().is_some_and(|k| k.is_interface)
            && let Some(params) = self.find_rule(c, "formalParameters")
            && let Some(list) = self.find_rule(params, "formalParameterList")
        {
            for p in self.child_ctxs(list) {
                if self.rule(p) != "formalParameter" || self.token_of(p, "ASSIGN").is_none() {
                    continue;
                }
                let name = self
                    .find_rule(p, "variableDeclaratorId")
                    .map(|i| self.ctx_text(i))
                    .unwrap_or_default();
                let value = self
                    .child_ctxs(p)
                    .into_iter()
                    .rfind(|&x| self.p.ctxs[x].rule == self.p.info.expression_rule)
                    .map(|e| self.ast_text(e))
                    .unwrap_or_default();
                return Err(self.at_node(
                    &format!(
                        "Cannot specify default value for method parameter '{name} = {value}' inside an interface"
                    ),
                    p,
                ));
            }
        }
        let mut constructor = false;
        if let Some(k) = &class {
            if return_type.is_none() && body.is_some() && k.name.as_deref() == Some(name.as_str()) {
                constructor = true;
                if let Some(b) = body
                    && let Some((call, text)) = self.misplaced_constructor_call(b)
                {
                    return Err(self.at_node(
                        &format!("{text} should be the first statement in the constructor[{name}]"),
                        call,
                    ));
                }
            } else if return_type.is_none() && body.is_some() && mods.is_empty() {
                return Err(self.at_ctx(&format!("Invalid method declaration: {name}"), c));
            }
            if let Some(e) = self.find_rule(c, "elementValue") {
                self.visit(e)?;
            }
        }
        if let Some(tp) = self.find_rule(c, "typeParameters") {
            self.visit(tp)?;
        }
        // validateMethodDeclaration
        let has_body = body.is_some();
        let has_modifiers = mods_ctx.is_some_and(|m| self.find_rule(m, "modifiers").is_some());
        if (1..=3).contains(&self.p.ctxs[c].t) && !(has_modifiers || return_type.is_some()) {
            return Err(self.at_ctx("Modifiers or return type is required", c));
        }
        let is_static = self.has(&mods, "STATIC");
        let is_default = self.has(&mods, "DEFAULT");
        let is_abstract = self.has(&mods, "ABSTRACT")
            || (!constructor
                && class.as_ref().is_some_and(|k| {
                    !is_static && (k.is_interface || (k.defaults && !is_default))
                }));
        if ct == 9 {
            if is_abstract || !has_body {
                let msg = format!(
                    "You cannot define {} method[{name}] {}in the script. Try {}{}{}",
                    if is_abstract { "an abstract" } else { "a" },
                    if has_body { "" } else { "without method body " },
                    if is_abstract {
                        "removing the 'abstract'"
                    } else {
                        ""
                    },
                    if is_abstract && !has_body { " and" } else { "" },
                    if has_body {
                        ""
                    } else {
                        " adding a method body"
                    },
                );
                return Err(self.at_node(&msg, c));
            }
        } else if let Some(k) = &class {
            if ct == 4 && is_abstract && has_body {
                return Err(self.at_ctx("Abstract method should not have method body", c));
            }
            if ct == 3 && has_body {
                return Err(self.at_ctx("Annotation type element should not have body", c));
            }
            if !is_abstract && !has_body {
                return Err(self.at_node(
                    &format!(
                        "You defined a method[{name}] without a body. Try adding a method body, or declare it abstract"
                    ),
                    c,
                ));
            }
            if k.is_abstract && k.kind != 3 && !is_default && is_abstract && has_body {
                let tail = if k.is_interface {
                    ", or declare it default"
                } else {
                    ""
                };
                return Err(self.at_node(
                    &format!(
                        "You defined an abstract method[{name}] with a body. Try removing the method body{tail}"
                    ),
                    c,
                ));
            }
        }
        let label = if constructor { "Constructor" } else { "Method" };
        let volatile = self.ty("VOLATILE");
        if let Some(m) = mods.iter().find(|m| m.ty == volatile) {
            return Err(self.at_node(
                &format!("{label} has an incorrect modifier '{}'.", m.text),
                c,
            ));
        }
        if constructor {
            let invalid = [
                self.ty("STATIC"),
                self.ty("FINAL"),
                self.ty("ABSTRACT"),
                self.ty("NATIVE"),
            ];
            if let Some(m) = mods.iter().find(|m| invalid.contains(&m.ty)) {
                return Err(self.at_node(
                    &format!("Constructor has an incorrect modifier '{}'.", m.text),
                    c,
                ));
            }
        }
        Ok(())
    }

    /// `checkThisAndSuperConstructorCall`: a `this(...)` or `super(...)` statement that is not
    /// the first one; its expression and `getText()`.
    fn misplaced_constructor_call(&self, body: CtxId) -> Option<(CtxId, String)> {
        let block = self.find_rule(body, "block")?;
        let opt = self.find_rule(block, "blockStatementsOpt")?;
        let stmts = self.find_rule(opt, "blockStatements")?;
        let list: Vec<CtxId> = self
            .child_ctxs(stmts)
            .into_iter()
            .filter(|&x| self.rule(x) == "blockStatement")
            .collect();
        for &s in list.iter().skip(1) {
            let Some(expr) = self.statement_expression(s) else {
                continue;
            };
            if let Some(text) = self.constructor_call_text(expr) {
                return Some((expr, text));
            }
        }
        None
    }

    /// The expression of an expression statement without arguments.
    fn statement_expression(&self, block_statement: CtxId) -> Option<CtxId> {
        let stmt = self.find_rule(block_statement, "statement")?;
        if self.class(stmt) != "ExpressionStmtAlt" {
            return None;
        }
        let se = self.child_ctxs(stmt).into_iter().next()?;
        let cmd = self.find_rule(se, "commandExpression")?;
        let kids = self.child_ctxs(cmd);
        (kids.len() == 1).then(|| kids[0])
    }

    /// `this(...)` or `super(...)`: `ConstructorCallExpression.getText()`.
    fn constructor_call_text(&self, expr: CtxId) -> Option<String> {
        if self.class(expr) != "PostfixExprAlt" {
            return None;
        }
        let postfix = self.child_ctxs(expr).into_iter().next()?;
        if !self.child_tokens(postfix).is_empty() {
            return None;
        }
        let path = self.child_ctxs(postfix).into_iter().next()?;
        let kids = self.child_ctxs(path);
        if kids.len() != 2 || self.rule(kids[1]) != "pathElement" || self.p.ctxs[kids[1]].t != 2 {
            return None;
        }
        let who = match self.class(kids[0]) {
            "ThisPrmrAlt" => "this",
            "SuperPrmrAlt" => "super",
            _ => return None,
        };
        let args = self.find_rule(kids[1], "arguments")?;
        let list = self
            .child_ctxs(args)
            .into_iter()
            .find(|&x| self.class(x) == "EnhancedArgumentListInPar");
        let texts: Vec<String> = list
            .map(|l| {
                self.child_ctxs(l)
                    .into_iter()
                    .map(|e| self.original_text(e))
                    .collect()
            })
            .unwrap_or_default();
        Some(format!("{who} ({})", texts.join(", ")))
    }

    /// `visitFormalParameterList`: var-arg position, each parameter's modifiers, duplicates.
    pub(super) fn formal_parameter_list(&mut self, c: CtxId) -> Result<(), Thrown> {
        let params: Vec<CtxId> = self
            .child_ctxs(c)
            .into_iter()
            .filter(|&x| self.rule(x) == "formalParameter")
            .collect();
        for &p in params.iter().take(params.len().saturating_sub(1)) {
            if self.token_of(p, "ELLIPSIS").is_some() {
                return Err(self.at_ctx("The var-arg parameter strs must be the last parameter", p));
            }
        }
        let mut names: Vec<(String, CtxId)> = Vec::new();
        for x in self.child_ctxs(c) {
            match self.rule(x) {
                "thisFormalParameter" => {
                    self.visit(x)?;
                    names.push(("this".to_owned(), x));
                }
                "formalParameter" => {
                    let kids = self.child_ctxs(x);
                    if let Some(t) = kids.iter().copied().find(|&k| self.rule(k) == "type") {
                        self.visit(t)?;
                    }
                    let mods = self.modifiers(self.find_rule(x, "variableModifiersOpt"));
                    self.validate_modifiers(&mods)?;
                    let id = self.find_rule(x, "variableDeclaratorId");
                    if let Some(i) = id {
                        self.visit(i)?;
                    }
                    for k in kids {
                        if !matches!(
                            self.rule(k),
                            "type" | "variableModifiersOpt" | "variableDeclaratorId"
                        ) {
                            self.visit(k)?;
                        }
                    }
                    names.push((id.map(|i| self.ctx_text(i)).unwrap_or_default(), x));
                }
                _ => self.visit(x)?,
            }
        }
        for i in (0..names.len()).rev() {
            if names
                .iter()
                .enumerate()
                .any(|(j, (n, _))| j != i && *n == names[i].0)
            {
                return Err(self.at_node(
                    &format!("Duplicated parameter '{}' found.", names[i].0),
                    names[i].1,
                ));
            }
        }
        Ok(())
    }
}
