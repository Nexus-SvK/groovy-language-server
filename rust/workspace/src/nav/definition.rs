//! `GroovyASTUtils.getDefinition`, `getTypeDefinition` and `getTypeOfNode`, the call and
//! member lookups they make, and `DefinitionProvider` / `TypeDefinitionProvider` (unit 7).

use super::*;
use crate::visitor::Initial;

impl<'a> Nav<'a> {
    /// The provider's answer: `[]` or one location.
    pub fn definition(
        &self,
        type_definition: bool,
        request_uri: &str,
        line: i64,
        character: i64,
    ) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(json!([]));
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(json!([]));
        };
        let def = if type_definition {
            self.type_definition(offset)?
        } else {
            self.get_definition(offset, true)?
        };
        let location = match def {
            Some(Def::Node(at)) => {
                let n = self.node(at);
                if n.line == -1 || n.column == -1 {
                    None
                } else if self.unindexed(at) {
                    // `getURI` is null: the request's URI
                    Some(location(request_uri, n))
                } else {
                    Some(location(&self.file(at).uri, n))
                }
            }
            // not in the lookup table: `getURI` is null and the request's URI is used
            Some(Def::Backing(at)) => {
                let n = self.node(at);
                (n.line != -1 && n.column != -1).then(|| location(request_uri, n))
            }
            Some(Def::Unindexed { span, .. }) => (span[0] != -1 && span[1] != -1).then(|| {
                let n = Node {
                    line: span[0],
                    column: span[1],
                    last_line: span[2],
                    last_column: span[3],
                    ..self.node(offset).clone()
                };
                location(request_uri, &n)
            }),
            Some(Def::Unplaced(_)) | None => None,
        };
        self.check_linked()?;
        Ok(Value::Array(location.into_iter().collect()))
    }

    // --- GroovyASTUtils.getDefinition

    pub(super) fn get_definition(&self, at: At, strict: bool) -> R<Option<Def>> {
        let parent = self.parent(at);
        let mut node = at;
        if self.kind(at) == "ExpressionStatement" {
            match self.child(at, 0) {
                Some(e) => node = e,
                // an EmptyExpression, which the index does not hold
                None => return Ok(None),
            }
        }
        let kind = self.kind(node).to_owned();
        Ok(match kind.as_str() {
            k if is_class(k) => self.original_class(&self.class_name(node), strict)?,
            "ConstructorCallExpression" => self.method_from_call(node)?.map(|c| c.def),
            "DeclarationExpression" => {
                let left = self.child(node, 0).ok_or(Unanswered(line!()))?;
                if self.kind(left) == "VariableExpression" {
                    let origin = self
                        .facts(left)
                        .origin_type
                        .as_deref()
                        .ok_or(Unanswered(line!()))?
                        .to_owned();
                    self.original_class(&origin, strict)?
                } else {
                    None
                }
            }
            "ClassExpression" => {
                let t = self
                    .facts(node)
                    .ty
                    .as_deref()
                    .ok_or(Unanswered(line!()))?
                    .to_owned();
                self.original_class(&t, strict)?
            }
            "ImportNode" => match self.facts(node).import_type.as_deref() {
                Some(t) => self.original_class(t, strict)?,
                None => None,
            },
            "MethodNode" | "ConstructorNode" => Some(Def::Node(node)),
            "ConstantExpression" => match parent {
                Some(p) if self.kind(p) == "MethodCallExpression" => {
                    self.method_from_call(p)?.map(|c| c.def)
                }
                Some(p) if is_property_expression(self.kind(p)) => self.member_of_property(p)?,
                _ => None,
            },
            "VariableExpression" => self.accessed(node)?,
            "Parameter" | "FieldNode" | "PropertyNode" => Some(Def::Node(node)),
            _ => None,
        })
    }

    pub(super) fn type_definition(&self, at: At) -> R<Option<Def>> {
        let Some(def) = self.get_definition(at, false)? else {
            return Ok(None);
        };
        let ty = match &def {
            Def::Node(n) => match self.kind(*n) {
                "MethodNode" | "ConstructorNode" => self.facts(*n).return_type.as_deref(),
                "VariableExpression" | "Parameter" | "FieldNode" | "PropertyNode" => {
                    self.facts(*n).origin_type.as_deref()
                }
                _ => return Ok(None),
            }
            .ok_or(Unanswered(line!()))?
            .to_owned(),
            Def::Backing(p) => self
                .facts(*p)
                .origin_type
                .as_deref()
                .ok_or(Unanswered(line!()))?
                .to_owned(),
            Def::Unplaced(Unplaced::Method { ret, .. }) => ret.clone(),
            Def::Unplaced(Unplaced::Variable { origin, .. }) => origin.clone(),
            Def::Unplaced(Unplaced::Class { .. }) => return Ok(None),
            Def::Unindexed { origin, .. } => origin.clone(),
        };
        self.original_class(&ty, true)
    }

    /// `tryToResolveOriginalClassNode`: the workspace class of that name.
    pub(super) fn original_class(&self, name: &str, strict: bool) -> R<Option<Def>> {
        // getClassNodes(): the visitor's classes only
        match self.workspace_class(name)?.filter(|c| !self.unindexed(*c)) {
            Some(c) => Ok(Some(Def::Node(c))),
            None if strict => Ok(None),
            None => Ok(Some(Def::Unplaced(Unplaced::Class {
                name: name.to_owned(),
            }))),
        }
    }

    /// The class node the visitor holds for a class name (`getClassNodes()`, which are the
    /// classes visited with the module as their parent).
    pub(super) fn workspace_class(&self, name: &str) -> R<Option<At>> {
        if self.classes.borrow().is_none() {
            let mut map: HashMap<String, Vec<At>> = HashMap::new();
            for (file, f) in self.v.files.iter().enumerate() {
                for (idx, n) in f.nodes.iter().enumerate() {
                    if !is_class(&n.kind) {
                        continue;
                    }
                    let at = At { file, idx };
                    if matches!(self.parent(at), Some(p) if self.kind(p) == "ModuleNode") {
                        map.entry(self.class_name(at)).or_default().push(at);
                    }
                }
            }
            *self.classes.borrow_mut() = Some(map);
        }
        let found: Vec<At> = self
            .classes
            .borrow()
            .as_ref()
            .and_then(|m| m.get(name).cloned())
            .unwrap_or_default();
        match found.as_slice() {
            [] if self.linked.classes.contains(name) => {
                // compiled, but not in the index: the class node Java links
                let n = self.v.files.len();
                for (i, f) in self.linked.files.iter().enumerate() {
                    for (idx, node) in f.nodes.iter().enumerate() {
                        let top = matches!(node.parent, Some(Ok(p)) if f.nodes.get(p).is_some_and(|x| x.kind == "ModuleNode"));
                        if top
                            && is_class(&node.kind)
                            && self.class_name(At { file: n + i, idx }) == name
                        {
                            self.touch(n + i);
                            return Ok(Some(At { file: n + i, idx }));
                        }
                    }
                }
                Err(Unanswered(line!()))
            }
            [] => Ok(None),
            [one] => {
                self.touch(one.file);
                Ok(Some(*one))
            }
            // which one wins depends on HashMap order over the files
            _ => Err(Unanswered(line!())),
        }
    }

    /// The variable a `VariableExpression` is bound to.
    pub(super) fn accessed(&self, at: At) -> R<Option<Def>> {
        let facts = &self.node(at).facts;
        let Some(accessed) = facts.accessed.as_deref() else {
            return Ok(None);
        };
        if accessed.starts_with("dynamic ") {
            return Ok(None);
        }
        let kind = accessed.split(' ').next().unwrap_or_default();
        let name = self.node(at).name.clone().unwrap_or_default();
        let Some(span) = &facts.accessed_span else {
            let origin = facts.origin_type.as_deref().unwrap_or(OBJECT).to_owned();
            let text = format!("{} {name}", name_without_package(&origin));
            if accessed != "Parameter it" {
                if self.node(at).line == -1 {
                    // a parameter of code Groovy generated: never a cursor's definition
                    return Ok(Some(Def::Unplaced(Unplaced::Variable {
                        origin,
                        text,
                        key: None,
                    })));
                }
                // a catch parameter (Groovy gives it no position): its catch block's
                let mut catches = vec![];
                let mut c = self.parent(at);
                while let Some(x) = c {
                    if self.kind(x) == "CatchStatement" {
                        catches.push(self.canon(x));
                    }
                    c = self.parent(x);
                }
                let key = match catches.as_slice() {
                    [one] => format!("catch {} {} {name}", one.file, one.idx),
                    // nested catches: which one declares it is not in the index
                    _ => String::new(),
                };
                return Ok(Some(Def::Unplaced(Unplaced::Variable {
                    origin,
                    text,
                    key: Some(key),
                })));
            }
            // the implicit `it` of a closure
            // each closure without parameters declares its own `it`
            let mut closure = self.parent(at);
            while let Some(c) = closure {
                if self.kind(c) == "ClosureExpression" && self.node(c).facts.implicit_it {
                    break;
                }
                closure = self.parent(c);
            }
            let key = Some(closure.map_or_else(String::new, |c| {
                let c = self.canon(c);
                format!("it {} {}", c.file, c.idx)
            }));
            return Ok(Some(Def::Unplaced(Unplaced::Variable {
                origin,
                text,
                key,
            })));
        };
        if kind == "FieldNode" {
            let owner = facts.accessed_class.as_deref().ok_or(Unanswered(line!()))?;
            let class = self.workspace_class(owner)?.ok_or(Unanswered(line!()))?;
            return self
                .declared_field(class, &name)?
                .ok_or(Unanswered(line!()))
                .map(Some);
        }
        let file = &self.file(at).nodes;
        let found = file.iter().position(|n| {
            n.kind == kind
                && n.name.as_deref() == Some(name.as_str())
                && [n.line, n.column, n.last_line, n.last_column] == span[..]
        });
        match found {
            Some(idx) => Ok(Some(Def::Node(At { file: at.file, idx }))),
            None if kind == "Parameter" && span.len() == 4 => {
                let default_type = match facts.accessed_has_default {
                    Some(false) => None,
                    Some(true) => Some(
                        facts
                            .accessed_default_type
                            .as_deref()
                            .ok_or(Unanswered(line!()))?
                            .to_owned(),
                    ),
                    None => return Err(Unanswered(line!())),
                };
                Ok(Some(Def::Unindexed {
                    default_type,
                    dynamic: facts.dynamic,
                    span: [span[0], span[1], span[2], span[3]],
                    origin: facts
                        .origin_type
                        .as_deref()
                        .ok_or(Unanswered(line!()))?
                        .to_owned(),
                    name,
                }))
            }
            None => Err(Unanswered(line!())),
        }
    }

    // --- getTypeOfNode

    pub(super) fn type_of(&self, at: At) -> R<Option<String>> {
        let kind = self.kind(at).to_owned();
        let own = || -> R<Option<String>> {
            Ok(Some(
                self.facts(at)
                    .ty
                    .as_deref()
                    .ok_or(Unanswered(line!()))?
                    .to_owned(),
            ))
        };
        match kind.as_str() {
            "BinaryExpression" if self.node(at).name.as_deref() == Some("[") => {
                let left = self.child(at, 0).ok_or(Unanswered(line!()))?;
                let lt = self.facts(left).ty.as_deref().ok_or(Unanswered(line!()))?;
                if let Some(component) = component_of(lt) {
                    return Ok(Some(component));
                }
                own()
            }
            "ClassExpression" | "ConstructorCallExpression" => own(),
            "MethodCallExpression" => match self.method_from_call(at)? {
                Some(c) => Ok(Some(c.ret)),
                None => own(),
            },
            k if is_property_expression(k) => match self.member_of_property(at)? {
                Some(def) => self.type_of_variable(&def),
                None => own(),
            },
            "VariableExpression" => {
                let name = self.node(at).name.clone().unwrap_or_default();
                if name == "this" {
                    let mut current = Some(at);
                    while let Some(c) = current {
                        if is_class(self.kind(c)) {
                            return Ok(Some(self.class_name(c)));
                        }
                        current = self.parent(c);
                    }
                } else if self.node(at).facts.dynamic
                    && let Some(t) = self.inferred(at)?
                {
                    return Ok(Some(t));
                }
                Ok(Some(
                    self.facts(at)
                        .origin_type
                        .as_deref()
                        .ok_or(Unanswered(line!()))?
                        .to_owned(),
                ))
            }
            k if k.ends_with("Expression") => own(),
            _ => Ok(None),
        }
    }

    /// The dynamic variable's type from its declaration: the initial value, or the right side
    /// of its declaring expression.
    pub(super) fn inferred(&self, use_at: At) -> R<Option<String>> {
        match self.accessed(use_at)? {
            Some(Def::Node(d)) => match self.kind(d) {
                "VariableExpression" => {
                    let Some(decl) = self.parent(d) else {
                        return Ok(None);
                    };
                    if self.kind(decl) != "DeclarationExpression" {
                        return Ok(None);
                    }
                    match self.children(decl).into_iter().find(|c| *c != d) {
                        Some(right) => self.type_of(right),
                        // `def x`: the right side is an EmptyExpression
                        None => Ok(Some(OBJECT.into())),
                    }
                }
                "Parameter" => match self.node(d).facts.has_default {
                    Some(false) => Ok(None),
                    Some(true) => Ok(Some(
                        self.facts(d)
                            .default_type
                            .as_deref()
                            .ok_or(Unanswered(line!()))?
                            .to_owned(),
                    )),
                    None => Err(Unanswered(line!())),
                },
                "FieldNode" | "PropertyNode" => self.initial_type(d),
                _ => Ok(None),
            },
            Some(Def::Backing(p)) => self.initial_type(p),
            Some(Def::Unindexed { default_type, .. }) => Ok(default_type),
            _ => Ok(None),
        }
    }

    pub(super) fn initial_type(&self, field: At) -> R<Option<String>> {
        match self.node(field).facts.initial {
            Initial::None => Ok(None),
            Initial::Index(idx) => self.type_of(At {
                file: field.file,
                idx,
            }),
            Initial::Unindexed => Err(Unanswered(line!())),
        }
    }

    /// `getTypeOfNode` of a property or field found through a property expression.
    pub(super) fn type_of_variable(&self, def: &Def) -> R<Option<String>> {
        match def {
            Def::Node(at) | Def::Backing(at) => {
                if self.node(*at).facts.dynamic
                    && let Some(t) = self.initial_type(*at)?
                {
                    return Ok(Some(t));
                }
                Ok(Some(
                    self.facts(*at)
                        .origin_type
                        .as_deref()
                        .ok_or(Unanswered(line!()))?
                        .to_owned(),
                ))
            }
            Def::Unplaced(Unplaced::Variable { origin, .. }) | Def::Unindexed { origin, .. } => {
                Ok(Some(origin.clone()))
            }
            Def::Unplaced(_) => Err(Unanswered(line!())),
        }
    }

    // --- calls and members

    /// `getMethodFromCallExpression`: the best scored overload.
    pub(super) fn method_from_call(&self, call: At) -> R<Option<Candidate>> {
        self.best_overload(call, -1)
    }

    /// `getMethodOverloadsFromCallExpression`, with the call's arguments node.
    pub(super) fn overloads(&self, call: At) -> R<(Vec<Candidate>, Option<At>)> {
        Ok(match self.kind(call) {
            "MethodCallExpression" => {
                let name = self.node(call).name.clone().unwrap_or_default();
                if name.is_empty() {
                    return Err(Unanswered(line!()));
                }
                let object = self.child(call, 0).ok_or(Unanswered(line!()))?;
                let candidates = match self.type_of(object)? {
                    Some(t) => self.methods(&t, &name)?,
                    None => vec![],
                };
                (candidates, self.child(call, 2))
            }
            "ConstructorCallExpression" => {
                let t = self
                    .facts(call)
                    .ty
                    .as_deref()
                    .ok_or(Unanswered(line!()))?
                    .to_owned();
                let mut candidates = self.constructors(&t)?;
                // `this(...)` / `super(...)`: ClassNode.THIS and SUPER are their own class nodes
                // for java.lang.Object, with their own constructor nodes
                if let Some(special) = self.facts(call).special.as_deref() {
                    for c in candidates.iter_mut() {
                        if let Def::Unplaced(Unplaced::Method { key: Some(key), .. }) = &mut c.def {
                            *key = format!("{special} {key}");
                        }
                    }
                }
                (candidates, self.child(call, 0))
            }
            _ => (vec![], None),
        })
    }

    /// `getMethodFromCallExpression(call, ast, argIndex)`: the best scored overload.
    pub(super) fn best_overload(&self, call: At, arg_index: i64) -> R<Option<Candidate>> {
        // arguments that are not an argument list (named arguments) give null whatever the
        // overloads are: decide that before reading any class
        let own_arguments = match self.kind(call) {
            "MethodCallExpression" => self.child(call, 2),
            "ConstructorCallExpression" => self.child(call, 0),
            _ => None,
        };
        if own_arguments.is_some_and(|a| self.kind(a) != "ArgumentListExpression") {
            return Ok(None);
        }
        let (candidates, arguments) = self.overloads(call)?;
        if candidates.is_empty() {
            return Ok(None);
        }
        // A call's arguments are its own node unless they are Groovy's shared empty argument
        // list, whose recorded parent is the last call that used it.
        let arguments = match arguments {
            Some(a) if self.kind(a) != "ArgumentListExpression" => return Ok(None),
            Some(a) => self.children(a),
            None => vec![],
        };
        let args: Vec<String> = arguments
            .into_iter()
            .map(|a| {
                self.facts(a)
                    .ty
                    .as_deref()
                    .map(str::to_owned)
                    .ok_or(Unanswered(line!()))
            })
            .collect::<R<_>>()?;
        let mut best: Option<(i64, Candidate)> = None;
        for c in candidates {
            let score = self.score(&c.params, &args, arg_index)?;
            // `Stream.max` keeps the earlier one on a tie
            if best.as_ref().is_none_or(|(b, _)| score > *b) {
                best = Some((score, c));
            }
        }
        Ok(best.map(|(_, c)| c))
    }

    /// `calculateArgumentsScore`: an argument index past the arguments counts as one more
    /// argument, of no type.
    pub(super) fn score(&self, params: &[String], args: &[String], arg_index: i64) -> R<i64> {
        let mut score = 0;
        let mut count = args.len();
        if arg_index >= count as i64 {
            count = arg_index as usize + 1;
        }
        let min = params.len().min(count);
        if min == 0 && params.len() == count {
            score += 1;
        }
        for (i, param) in params.iter().enumerate().take(min) {
            score += match args.get(i) {
                Some(a) if same_type(a, param) => 1000,
                Some(a) if self.derived_from(a, param)? => 100,
                // a type that does not match, or an extra parameter
                _ => 1,
            };
        }
        Ok(score)
    }

    /// `ClassNode.isDerivedFrom`.
    pub(super) fn derived_from(&self, this: &str, ty: &str) -> R<bool> {
        if this == "void" {
            return Ok(ty == "void");
        }
        if ty == OBJECT {
            return Ok(true);
        }
        if let (Some(a), Some(b)) = (component_of(this), component_of(ty))
            && b == OBJECT
            && !is_primitive(&a)
        {
            return Ok(true);
        }
        let mut node = Some(this.to_owned());
        let mut guard = 0;
        while let Some(n) = node {
            if same_type(ty, &n) {
                return Ok(true);
            }
            guard += 1;
            if guard > 64 {
                return Err(Unanswered(line!()));
            }
            node = self.super_class(&n)?;
        }
        Ok(false)
    }

    /// The class a type name stands for.
    pub(super) fn class(&self, name: &str) -> R<Class> {
        if let Some(c) = self.workspace_class(name)? {
            return Ok(Class::Workspace(c));
        }
        Ok(match self.types.external(name) {
            Some(f) => Class::External(f),
            None => Class::Unresolved,
        })
    }

    pub(super) fn super_class(&self, name: &str) -> R<Option<String>> {
        if name == OBJECT || is_primitive(name) {
            return Ok(None);
        }
        if component_of(name).is_some() {
            return Ok(Some(OBJECT.into()));
        }
        Ok(match self.class(name)? {
            Class::Workspace(c) => self.facts(c).super_class.as_deref().map(str::to_owned),
            Class::External(f) => f.super_class.as_ref().map(|s| s.name.clone()),
            Class::Unresolved => Some(OBJECT.into()),
        })
    }

    /// `ClassNode.getMethods(name)`: declared ones, then up the superclass chain.
    pub(super) fn methods(&self, ty: &str, name: &str) -> R<Vec<Candidate>> {
        let mut out = Vec::new();
        let mut current = Some(ty.to_owned());
        let mut guard = 0;
        while let Some(t) = current {
            guard += 1;
            if guard > 64 {
                return Err(Unanswered(line!()));
            }
            if is_primitive(&t) {
                break;
            }
            // an array class node has no members of its own; its superclass is Object
            if component_of(&t).is_some() {
                current = Some(OBJECT.into());
                continue;
            }
            current = match self.class(&t)? {
                Class::Workspace(c) => {
                    self.hidden(c, name)?;
                    for m in self.children(c) {
                        if self.kind(m) == "MethodNode"
                            && self.node(m).name.as_deref() == Some(name)
                        {
                            out.push(self.candidate(m)?);
                        }
                    }
                    self.facts(c).super_class.as_deref().map(str::to_owned)
                }
                Class::External(facts) => {
                    for (i, m) in facts
                        .methods
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| m.name == name)
                    {
                        let ret = m
                            .return_type
                            .as_ref()
                            .map_or("void", |r| &r.name)
                            .to_owned();
                        out.push(Candidate {
                            def: Def::Unplaced(Unplaced::Method {
                                ret: ret.clone(),
                                text: external_method_text(m, &facts.name),
                                params: external_param_texts(m),
                                key: plain(&facts, m.modifiers)
                                    .then(|| format!("{}#{i}", facts.name)),
                            }),
                            params: m.parameters.iter().map(|p| p.ty.name.clone()).collect(),
                            ret,
                        });
                    }
                    facts.super_class.as_ref().map(|s| s.name.clone())
                }
                Class::Unresolved => Some(OBJECT.into()),
            };
        }
        Ok(out)
    }

    /// `ClassNode.getDeclaredConstructors()`.
    pub(super) fn constructors(&self, ty: &str) -> R<Vec<Candidate>> {
        if is_primitive(ty) || component_of(ty).is_some() {
            return Err(Unanswered(line!()));
        }
        match self.class(ty)? {
            Class::Workspace(c) => {
                self.hidden(c, "<init>")?;
                self.children(c)
                    .into_iter()
                    .filter(|m| self.kind(*m) == "ConstructorNode")
                    .map(|m| self.candidate(m))
                    .collect()
            }
            Class::External(facts) => Ok(facts
                .constructors
                .iter()
                .enumerate()
                .map(|(i, m)| Candidate {
                    def: Def::Unplaced(Unplaced::Method {
                        ret: "void".into(),
                        text: external_method_text(m, &facts.name),
                        params: external_param_texts(m),
                        key: plain(&facts, m.modifiers)
                            .then(|| format!("{}#<init>{i}", facts.name)),
                    }),
                    params: m.parameters.iter().map(|p| p.ty.name.clone()).collect(),
                    ret: "void".into(),
                })
                .collect()),
            Class::Unresolved => Ok(vec![]),
        }
    }

    /// Groovy generates some members as synthetic, so the index does not show them; a lookup
    /// that could find one is left to Java: the dispatchers of a class with inner classes
    /// (`this$dist$...`), the missing-member handlers of inner classes, enum bridge
    /// constructors.
    pub(super) fn hidden(&self, class: At, member: &str) -> R<()> {
        let enum_class = self.node(class).modifiers & ACC_ENUM != 0;
        let generated = member.starts_with("this$")
            || member.starts_with('$')
            || member == "methodMissing"
            || member == "propertyMissing"
            || (member == "<init>" && enum_class);
        if generated {
            return Err(Unanswered(line!()));
        }
        Ok(())
    }

    pub(super) fn candidate(&self, m: At) -> R<Candidate> {
        let params = self
            .children(m)
            .into_iter()
            .filter(|p| self.kind(*p) == "Parameter")
            .map(|p| {
                self.facts(p)
                    .param_type
                    .as_deref()
                    .map(str::to_owned)
                    .ok_or(Unanswered(line!()))
            })
            .collect::<R<_>>()?;
        Ok(Candidate {
            def: Def::Node(m),
            params,
            ret: self
                .facts(m)
                .return_type
                .as_deref()
                .ok_or(Unanswered(line!()))?
                .to_owned(),
        })
    }

    /// `getPropertyFromExpression`, then `getFieldFromExpression`.
    pub(super) fn member_of_property(&self, expr: At) -> R<Option<Def>> {
        let name = self.node(expr).name.clone().unwrap_or_default();
        if name.is_empty() {
            return Err(Unanswered(line!()));
        }
        let object = self.child(expr, 0).ok_or(Unanswered(line!()))?;
        let Some(t) = self.type_of(object)? else {
            return Ok(None);
        };
        // only source classes have properties
        if let Class::Workspace(c) = self.class(&t)? {
            let property = self.children(c).into_iter().find(|p| {
                self.kind(*p) == "PropertyNode" && self.node(*p).name.as_deref() == Some(&name)
            });
            if let Some(p) = property {
                return Ok(Some(Def::Node(p)));
            }
        }
        self.field(&t, &name)
    }

    /// `ClassNode.getField(name)`: declared, then up the superclass chain.
    pub(super) fn field(&self, ty: &str, name: &str) -> R<Option<Def>> {
        let mut current = Some(ty.to_owned());
        let mut guard = 0;
        while let Some(t) = current {
            guard += 1;
            if guard > 64 {
                return Err(Unanswered(line!()));
            }
            if is_primitive(&t) {
                return Ok(None);
            }
            if component_of(&t).is_some() {
                current = Some(OBJECT.into());
                continue;
            }
            current = match self.class(&t)? {
                Class::Workspace(c) => {
                    self.hidden(c, name)?;
                    if let Some(d) = self.declared_field(c, name)? {
                        return Ok(Some(d));
                    }
                    self.facts(c).super_class.as_deref().map(str::to_owned)
                }
                Class::External(facts) => {
                    if let Some(f) = facts.fields.iter().find(|f| f.name == name) {
                        return Ok(Some(Def::Unplaced(Unplaced::Variable {
                            key: plain(&facts, f.modifiers)
                                .then(|| format!("{}.{}", facts.name, f.name)),
                            origin: f.ty.name.clone(),
                            text: format!(
                                "{}{} {}",
                                field_modifiers(f.modifiers as i64),
                                f.ty.name_without_package,
                                f.name
                            ),
                        })));
                    }
                    facts.super_class.as_ref().map(|s| s.name.clone())
                }
                Class::Unresolved => Some(OBJECT.into()),
            };
        }
        Ok(None)
    }

    /// `getDeclaredField`: a field, or a property's backing field.
    pub(super) fn declared_field(&self, class: At, name: &str) -> R<Option<Def>> {
        let members = self.children(class);
        let named = |kind: &str| {
            members
                .iter()
                .find(|m| self.kind(**m) == kind && self.node(**m).name.as_deref() == Some(name))
                .copied()
        };
        if let Some(f) = named("FieldNode") {
            return Ok(Some(Def::Node(f)));
        }
        Ok(named("PropertyNode").map(Def::Backing))
    }
}

/// Whether a class-path member is a plain node. A decompiled class's private members are
/// lazy proxies (`LazyMethodNode`, ...), whose `equals` is false even for themselves.
pub(super) fn plain(facts: &groovyls_classpath::ClassFacts, modifiers: u32) -> bool {
    facts.kind == groovyls_classpath::NodeKind::Reflected || modifiers & 0x0002 == 0
}
