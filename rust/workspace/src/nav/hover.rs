//! `HoverProvider` and what it prints: `GroovyNodeToStringUtils`, `GroovydocUtils` (unit 8).

use super::*;

impl<'a> Nav<'a> {
    /// `HoverProvider.provideHover`: `null`, or the node printed as Groovy with its Groovydoc.
    pub fn hover(&self, line: i64, character: i64) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(Value::Null);
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(Value::Null);
        };
        let answer = match self.get_definition(offset, false)? {
            None => Value::Null,
            Some(def) => match self.content(&def)? {
                None => Value::Null,
                Some(content) => {
                    let mut value = format!("```groovy\n{content}\n```");
                    if let Some(doc) = self.doc(&def) {
                        value.push_str("\n\n---\n\n");
                        value.push_str(&groovydoc_markdown(doc)?);
                    }
                    json!({"contents": {"kind": "markdown", "value": value}})
                }
            },
        };
        self.check_linked()?;
        Ok(answer)
    }

    /// `HoverProvider.getContent`.
    pub(super) fn content(&self, def: &Def) -> R<Option<String>> {
        Ok(Some(match def {
            Def::Node(at) => {
                let kind = self.kind(*at);
                if is_class(kind) {
                    self.class_text(*at)
                } else if kind == "MethodNode" || kind == "ConstructorNode" {
                    self.method_text(*at)?
                } else if kind == "FieldNode" {
                    let ty = self.variable_type(def)?;
                    format!(
                        "{}{} {}",
                        field_modifiers(self.node(*at).modifiers),
                        name_without_package(&ty),
                        self.node(*at).name.as_deref().unwrap_or_default()
                    )
                } else if matches!(kind, "VariableExpression" | "Parameter" | "PropertyNode") {
                    let ty = self.variable_type(def)?;
                    format!(
                        "{} {}",
                        name_without_package(&ty),
                        self.node(*at).name.as_deref().unwrap_or_default()
                    )
                } else {
                    return Ok(None);
                }
            }
            Def::Backing(p) => {
                // AstBuilder: the field gets the property's modifiers, private instead of public
                let modifiers = (self.node(*p).modifiers & !ACC_PUBLIC) | ACC_PRIVATE;
                format!(
                    "{}{} {}",
                    field_modifiers(modifiers),
                    name_without_package(&self.variable_type(def)?),
                    self.node(*p).name.as_deref().unwrap_or_default()
                )
            }
            Def::Unindexed {
                origin,
                name,
                default_type,
                dynamic,
                ..
            } => {
                let ty = match default_type {
                    Some(t) if *dynamic => t,
                    _ => origin,
                };
                format!("{} {name}", name_without_package(ty))
            }
            Def::Unplaced(Unplaced::Method { text, .. })
            | Def::Unplaced(Unplaced::Variable { text, .. }) => text.clone(),
            Def::Unplaced(Unplaced::Class { name }) => self.external_class_text(name)?,
        }))
    }

    /// `getTypeOfNode` of a variable hover prints; Java fails on a null type.
    pub(super) fn variable_type(&self, def: &Def) -> R<String> {
        let ty = match def {
            Def::Node(at) if self.kind(*at) == "VariableExpression" => self.type_of(*at)?,
            Def::Node(at) if self.kind(*at) == "Parameter" => Some(self.parameter_type(*at)?),
            _ => self.type_of_variable(def)?,
        };
        ty.ok_or(Unanswered(line!()))
    }

    /// `getTypeOfNode` of a parameter: its declared type, unless it is dynamic with a default
    /// value (whose type the index does not hold).
    pub(super) fn parameter_type(&self, p: At) -> R<String> {
        let facts = &self.node(p).facts;
        if facts.dynamic {
            match facts.has_default {
                Some(false) => {}
                Some(true) => {
                    return Ok(self
                        .facts(p)
                        .default_type
                        .as_deref()
                        .ok_or(Unanswered(line!()))?
                        .to_owned());
                }
                None => return Err(Unanswered(line!())),
            }
        }
        Ok(self
            .facts(p)
            .origin_type
            .as_deref()
            .ok_or(Unanswered(line!()))?
            .to_owned())
    }

    /// `classToString` of a source class.
    pub(super) fn class_text(&self, at: At) -> String {
        let n = self.node(at);
        class_text(
            &self.class_name(at),
            n.modifiers,
            n.facts.synthetic_public,
            self.facts(at).super_class.as_deref(),
        )
    }

    /// `variableToString` of a source method's parameters.
    pub(super) fn param_texts(&self, at: At) -> R<Vec<String>> {
        self.children(at)
            .into_iter()
            .filter(|p| self.kind(*p) == "Parameter")
            .map(|p| {
                Ok(format!(
                    "{} {}",
                    name_without_package(&self.parameter_type(p)?),
                    self.node(p).name.as_deref().unwrap_or_default()
                ))
            })
            .collect()
    }

    /// `methodToString` / `constructorToString` of a source method.
    pub(super) fn method_text(&self, at: At) -> R<String> {
        let params = self.param_texts(at)?.join(", ");
        let n = self.node(at);
        if n.kind == "ConstructorNode" {
            let class = self.parent(at).ok_or(Unanswered(line!()))?;
            return Ok(format!("{}({params})", self.class_name(class)));
        }
        let synthetic_public = n.facts.synthetic_public;
        let ret = self
            .facts(at)
            .return_type
            .as_deref()
            .ok_or(Unanswered(line!()))?;
        Ok(format!(
            "{}{} {}({params})",
            method_modifiers(n.modifiers, synthetic_public),
            name_without_package(ret),
            n.name.as_deref().unwrap_or_default()
        ))
    }

    /// The Groovydoc of an annotated node.
    pub(super) fn doc(&self, def: &Def) -> Option<&str> {
        match def {
            Def::Node(at) | Def::Backing(at) if self.kind(*at) != "VariableExpression" => {
                self.node(*at).facts.doc.as_deref()
            }
            _ => None,
        }
    }

    /// `classToString` of a class outside the workspace (or not resolved): never synthetic
    /// public.
    pub(super) fn external_class_text(&self, name: &str) -> R<String> {
        // primitives and JVM-named arrays are backed by a java.lang.Class: public abstract
        // final; arrays of other types are plain public class nodes
        if is_primitive(name) || name.starts_with('[') {
            return Ok(class_text(
                name,
                ACC_PUBLIC | ACC_ABSTRACT | ACC_FINAL,
                false,
                None,
            ));
        }
        if component_of(name).is_some() {
            return Ok(class_text(name, ACC_PUBLIC, false, Some(OBJECT)));
        }
        // a class Java links but does not index: a reference to it shows its facts
        if let Some(c) = self.workspace_class(name)? {
            return Ok(class_text(
                name,
                self.node(c).modifiers,
                false,
                self.facts(c).super_class.as_deref(),
            ));
        }
        Ok(match self.types.external(name) {
            Some(f) => class_text(
                &f.name,
                i64::from(f.modifiers),
                false,
                f.super_class.as_ref().map(|s| s.name.as_str()),
            ),
            None => class_text(name, ACC_PUBLIC, false, Some(OBJECT)),
        })
    }
}

/// `ClassNode.getNameWithoutPackage()`.
pub(super) fn name_without_package(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => name,
    }
}

/// `classToString`.
pub(super) fn class_text(
    name: &str,
    modifiers: i64,
    synthetic_public: bool,
    sup: Option<&str>,
) -> String {
    let mut b = String::new();
    if let Some(i) = name.rfind('.').filter(|i| *i > 0) {
        b.push_str("package ");
        b.push_str(&name[..i]);
        b.push('\n');
    }
    if !synthetic_public {
        b.push_str("public ");
    }
    if modifiers & ACC_ABSTRACT != 0 {
        b.push_str("abstract ");
    }
    b.push_str(if modifiers & ACC_INTERFACE != 0 {
        "interface "
    } else if modifiers & ACC_ENUM != 0 {
        "enum "
    } else {
        "class "
    });
    b.push_str(name_without_package(name));
    if let Some(s) = sup.filter(|s| *s != OBJECT) {
        b.push_str(" extends ");
        b.push_str(name_without_package(s));
    }
    b
}

/// The modifiers `methodToString` prints.
pub(super) fn method_modifiers(m: i64, synthetic_public: bool) -> String {
    let mut b = String::new();
    if m & ACC_PUBLIC != 0 {
        if !synthetic_public {
            b.push_str("public ");
        }
    } else if m & ACC_PROTECTED != 0 {
        b.push_str("protected ");
    } else if m & ACC_PRIVATE != 0 {
        b.push_str("private ");
    }
    if m & ACC_STATIC != 0 {
        b.push_str("static ");
    }
    if m & ACC_FINAL != 0 {
        b.push_str("final ");
    }
    b
}

/// The modifiers `variableToString` prints for a field.
pub(super) fn field_modifiers(m: i64) -> String {
    let mut b = String::new();
    for (flag, word) in [
        (ACC_PUBLIC, "public "),
        (ACC_PROTECTED, "protected "),
        (ACC_PRIVATE, "private "),
        (ACC_FINAL, "final "),
        (ACC_STATIC, "static "),
    ] {
        if m & flag != 0 {
            b.push_str(word);
        }
    }
    b
}

/// `methodToString` / `constructorToString` of a class-path method.
pub(super) fn external_method_text(
    m: &groovyls_classpath::groovy::MethodFacts,
    owner: &str,
) -> String {
    let params = external_param_texts(m).join(", ");
    match &m.return_type {
        None => format!("{owner}({params})"),
        Some(r) => format!(
            "{}{} {}({params})",
            method_modifiers(i64::from(m.modifiers), false),
            r.name_without_package,
            m.name
        ),
    }
}

/// `variableToString` of a class-path method's parameters.
pub(super) fn external_param_texts(m: &groovyls_classpath::groovy::MethodFacts) -> Vec<String> {
    m.parameters
        .iter()
        .map(|p| format!("{} {}", p.ty.name_without_package, p.name))
        .collect()
}

/// `GroovydocUtils.groovydocToMarkdownDescription`.
pub(super) fn groovydoc_markdown(content: &str) -> R<String> {
    // String.split drops trailing empty strings
    let mut lines: Vec<String> = content.split('\n').map(str::to_owned).collect();
    while lines.last().is_some_and(String::is_empty) && lines.len() > 1 {
        lines.pop();
    }
    if lines.len() == 1 && lines[0].is_empty() && !content.is_empty() {
        // "\n" alone splits to nothing: Java fails on lines[0]
        return Err(Unanswered(line!()));
    }
    let n = lines.len();
    if n == 1
        && let Some(c) = lines[0].find("*/")
    {
        lines[0].truncate(c);
    }
    let mut out = String::new();
    let first: String = lines[0].chars().skip(3).collect();
    append_doc_line(&mut out, &first)?;
    for line in lines.iter().take(n.saturating_sub(1)).skip(1) {
        if line.contains('@') {
            continue;
        }
        if let Some(star) = line.find('*') {
            append_doc_line(&mut out, &line[star + 1..])?;
        }
    }
    Ok(out.trim_matches(|c: char| c <= ' ').to_owned())
}

pub(super) fn append_doc_line(out: &mut String, line: &str) -> R<()> {
    let line = reformat_doc_line(line)?;
    if !line.is_empty() {
        out.push_str(&line);
        out.push('\n');
    }
    Ok(())
}

/// `reformatLine`: Java's patterns with `\w` and `\s` spelled out as Java reads them (ASCII),
/// and the quote backreference as two alternatives.
pub(super) fn reformat_doc_line(line: &str) -> R<String> {
    use regex::{NoExpand, Regex};
    use std::sync::OnceLock;
    const W: &str = "[A-Za-z0-9_]";
    const S: &str = "[ \\t\\n\\x0B\\x0C\\r]";
    static RES: OnceLock<Option<Vec<Regex>>> = OnceLock::new();
    let res = RES
        .get_or_init(|| {
            [
                format!("<({W}+)(?:{S}+{W}+(?::{W}+)?=(?:\"[^\"']*\"|'[^\"']*'))*{S}*(/?)>"),
                "<pre>".into(),
                "</pre>".into(),
                "</?(?:em|i)>".into(),
                "</?(?:strong|b)>".into(),
                "</?code>".into(),
                "<hr ?/>".into(),
                "<(?:p|ul|ol|dl|li|dt|table|tr|div|blockquote)>".into(),
                format!("<br{S}*/?>{S}*"),
                format!("</?{W}+/?>"),
            ]
            .iter()
            .map(|p| Regex::new(p).ok())
            .collect()
        })
        .as_ref()
        .ok_or(Unanswered(line!()))?;
    let mut l = res[0].replace_all(line, "<$1$2>").into_owned();
    for (re, with) in res[1..].iter().zip([
        "\n\n```\n",
        "\n```\n",
        "_",
        "**",
        "`",
        "\n\n---\n\n",
        "\n\n",
        "  \n",
        "",
    ]) {
        l = re.replace_all(&l, NoExpand(with)).into_owned();
    }
    Ok(l)
}
