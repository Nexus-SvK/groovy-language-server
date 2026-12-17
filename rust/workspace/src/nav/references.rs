//! `ReferenceProvider`, `RenameProvider` and `getReferences`, with Java's object identity
//! (unit 9, ADR-022).

use super::*;

impl<'a> Nav<'a> {
    /// `ReferenceProvider.provideReferences`: the locations of the references.
    pub fn references(&self, line: i64, character: i64) -> R<Value> {
        let Some(file) = self.request else {
            return Ok(json!([]));
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(json!([]));
        };
        let refs = self.references_of(offset)?;
        // Groovy's ImportNode.hashCode() returns 0 the first time it is asked: the visitor's
        // lookup table never finds an import again, so its URI is null and
        // `astNodeToLocation` throws: the request fails with an internal error, as in Java.
        if refs
            .iter()
            .any(|at| self.kind(*at) == "ImportNode" && self.node(*at).line != -1)
        {
            return Err(Unanswered(line!()));
        }
        Ok(Value::Array(
            refs.into_iter()
                .filter(|at| self.node(*at).line != -1)
                .map(|at| location(&self.file(at).uri, self.node(at)))
                .collect(),
        ))
    }

    /// `RenameProvider.provideRename`: a workspace edit with the references renamed in the open
    /// documents (`text_of` gives an open document's text).
    pub fn rename(
        &self,
        line: i64,
        character: i64,
        new_name: &str,
        text_of: &dyn Fn(&str) -> Option<String>,
    ) -> R<Value> {
        let empty = json!({"documentChanges": []});
        let Some(file) = self.request else {
            return Ok(empty);
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(empty);
        };
        let mut changes: JavaMap<String, Vec<Value>> = JavaMap::default();
        for at in self.references_of(offset)? {
            // an import has no URI in the lookup table (see `references`): the request's is used,
            // and imports get no edit anyway
            if self.kind(at) == "ImportNode" {
                continue;
            }
            let uri = self.file(at).uri.clone();
            let n = self.node(at);
            let Some(node_range) = range(n) else { continue };
            let start = node_range.0;
            let Some(text) = text_of(&uri) else { continue };
            let contents = node_text(&text, node_range)?;
            let len = contents.len() as i64;
            let edit_range = match self.kind(at) {
                k if is_class(k) => {
                    if self.parent(at).is_none() {
                        // a class without a parent would also get a RenameFile
                        return Err(Unanswered(line!()));
                    }
                    let name = self.class_name(at);
                    let simple = name_without_package(&name);
                    // `dollarIndex != 01`: the outer prefix goes, unless `$` is the second char
                    let simple = match simple.find('$') {
                        Some(1) => simple,
                        Some(i) => &simple[i + 1..],
                        None => simple,
                    };
                    class_name_range(&contents, simple)?
                }
                "MethodNode" | "ConstructorNode" => {
                    method_name_range(&contents, n.name.as_deref().unwrap_or_default())?
                }
                "PropertyNode" => word_range(&contents, n.name.as_deref().unwrap_or_default())?,
                "ConstantExpression" | "VariableExpression" => Some((0, len)),
                _ => None,
            };
            let Some((from, to)) = edit_range else {
                continue;
            };
            let edit = json!({
                "newText": new_name,
                "range": {
                    "end": {"character": start.1 + to, "line": start.0},
                    "start": {"character": start.1 + from, "line": start.0},
                },
            });
            if let Some(list) = changes.get_mut(&uri) {
                list.push(edit);
            } else {
                let hash = groovyls_resolve::java::string_hash(&uri);
                changes.put(uri, vec![edit], hash);
            }
        }
        let mut document_changes = Vec::new();
        for (uri, edits) in changes.iter() {
            document_changes.insert(
                0,
                json!({"edits": edits, "textDocument": {"uri": uri, "version": null}}),
            );
        }
        Ok(json!({ "documentChanges": document_changes }))
    }

    /// `GroovyASTUtils.getReferences`: every indexed node whose definition is the same node as
    /// the offset node's (by identity; class nodes by name), in every file.
    pub(super) fn references_of(&self, offset: At) -> R<Vec<At>> {
        let Some(def) = self.get_definition(offset, true)? else {
            self.check_linked()?;
            return Ok(vec![]);
        };
        let key = self.identity(&def)?;
        self.check_linked()?;
        // a definition that equals nothing, not even itself
        let Some(key) = key else {
            return Ok(vec![]);
        };
        // Java checks the offset node's position, not the reference's
        if self.node(offset).line == -1 {
            return Ok(vec![]);
        }
        for f in &self.v.files {
            if self.added.get(&f.key) != Some(&f.added) {
                return Err(Unanswered(line!()));
            }
            if f.nodes
                .iter()
                .any(|n| n.facts["unmodelled"].as_bool() == Some(true))
            {
                return Err(Unanswered(line!()));
            }
        }
        let mut out = Vec::new();
        for (file, f) in self.v.files.iter().enumerate() {
            for idx in 0..f.nodes.len() {
                let at = At { file, idx };
                self.touched.borrow_mut().clear();
                let other = self.get_definition(at, false)?;
                // Files compiled after this one: it still points at their older nodes.
                let stale: Vec<usize> = self
                    .touched
                    .borrow()
                    .iter()
                    .copied()
                    .filter(|t| *t != file && self.version(*t) > f.added)
                    .collect();
                if !stale.is_empty() {
                    match &other {
                        // an older node is another object: never the definition
                        Some(Def::Node(d)) | Some(Def::Backing(d))
                            if stale.contains(&d.file) && !is_class(self.kind(*d)) =>
                        {
                            continue;
                        }
                        // class nodes compare by name, whatever version
                        Some(Def::Node(d))
                            if is_class(self.kind(*d)) && stale.iter().all(|t| *t == d.file) => {}
                        // found through an older file: Java's answer may differ
                        _ => return Err(Unanswered(line!())),
                    }
                }
                let other_key = match &other {
                    Some(o) => self.identity(o)?,
                    None => None,
                };
                if other_key.as_ref() == Some(&key) {
                    out.push(at);
                }
            }
        }
        Ok(out)
    }

    /// What `equals` compares a definition by; `None` when it equals nothing (decompiled
    /// class-path members).
    pub(super) fn identity(&self, def: &Def) -> R<Option<String>> {
        Ok(Some(match def {
            Def::Node(at) if is_class(self.kind(*at)) => format!("class {}", self.class_name(*at)),
            Def::Node(at) => {
                let c = self.canon(*at);
                format!("node {} {}", c.file, c.idx)
            }
            Def::Backing(at) => {
                let c = self.canon(*at);
                format!("backing {} {}", c.file, c.idx)
            }
            Def::Unplaced(Unplaced::Method { key, .. }) => match key {
                Some(k) => format!("method {k}"),
                None => return Ok(None),
            },
            Def::Unplaced(Unplaced::Variable { key, .. }) => match key.as_deref() {
                // an implicit `it` or catch parameter whose declaring node was not found
                Some("") => return Err(Unanswered(line!())),
                Some(k) => format!("variable {k}"),
                None => return Ok(None),
            },
            Def::Unplaced(Unplaced::Class { name }) => format!("class {name}"),
            Def::Unindexed { span, .. } => {
                format!("param {} {:?}", self.request.unwrap_or_default(), span)
            }
        }))
    }
}

/// `Ranges.getSubstring(text, range, 1)`: the node's text on its first line; empty when the
/// node spans lines (in UTF-16 units, as Java reads it; past the end Java reads `\u{FFFF}`).
pub(super) fn node_text(text: &str, (start, end): (Pos, Pos)) -> R<Vec<u16>> {
    if end.0 != start.0 {
        return Ok(vec![]);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut i = 0usize;
    // BufferedReader.readLine: \n, \r and \r\n end a line
    for _ in 0..start.0.max(0) {
        while i < units.len() && units[i] != u16::from(b'\n') && units[i] != u16::from(b'\r') {
            i += 1;
        }
        if i < units.len() {
            if units[i] == u16::from(b'\r') && units.get(i + 1) == Some(&u16::from(b'\n')) {
                i += 1;
            }
            i += 1;
        }
    }
    let i = i + start.1.max(0) as usize;
    let count = (end.1 - start.1).max(0) as usize;
    Ok((i..i + count)
        .map(|k| units.get(k).copied().unwrap_or(0xFFFF))
        .collect())
}

pub(super) fn is_word_unit(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(|c| c.is_alphanumeric() || c == '_')
}

pub(super) fn is_space_unit(u: u16) -> bool {
    matches!(u, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

/// Where `name` occurs as a whole word at `i` (`\bname\b`).
pub(super) fn word_at(text: &[u16], name: &[u16], i: usize) -> bool {
    text.get(i..i + name.len()) == Some(name)
        && (i == 0 || !is_word_unit(text[i - 1]) || !is_word_unit(name[0]))
        && text
            .get(i + name.len())
            .is_none_or(|u| !is_word_unit(*u) || name.last().is_some_and(|l| !is_word_unit(*l)))
}

/// A name Java's regex reads literally (it is put in the pattern unquoted).
pub(super) fn plain_name(name: &str) -> R<Vec<u16>> {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(Unanswered(line!()));
    }
    Ok(name.encode_utf16().collect())
}

/// `\bname\b`: the first match.
pub(super) fn word_range(text: &[u16], name: &str) -> R<Option<(i64, i64)>> {
    let name = plain_name(name)?;
    Ok((0..text.len())
        .find(|i| word_at(text, &name, *i))
        .map(|i| (i as i64, (i + name.len()) as i64)))
}

/// `\bname\b(?=\s*\()`: the first match; constructors (`<init>`) never match.
pub(super) fn method_name_range(text: &[u16], name: &str) -> R<Option<(i64, i64)>> {
    if name == "<init>" {
        return Ok(None);
    }
    let name = plain_name(name)?;
    Ok((0..text.len())
        .find(|i| {
            word_at(text, &name, *i) && {
                let mut j = i + name.len();
                while j < text.len() && is_space_unit(text[j]) {
                    j += 1;
                }
                text.get(j) == Some(&u16::from(b'('))
            }
        })
        .map(|i| (i as i64, (i + name.len()) as i64)))
}

/// `(class\s+)name\b`: the name's range.
pub(super) fn class_name_range(text: &[u16], name: &str) -> R<Option<(i64, i64)>> {
    if name.contains('$') {
        // `$` is an anchor in the pattern: it never matches
        return Ok(None);
    }
    let name = plain_name(name)?;
    let class: Vec<u16> = "class".encode_utf16().collect();
    for i in 0..text.len() {
        if text.get(i..i + 5) != Some(&class[..]) {
            continue;
        }
        let mut j = i + 5;
        if j >= text.len() || !is_space_unit(text[j]) {
            continue;
        }
        while j < text.len() && is_space_unit(text[j]) {
            j += 1;
        }
        let end = j + name.len();
        if text.get(j..end) == Some(&name[..]) && text.get(end).is_none_or(|u| !is_word_unit(*u)) {
            return Ok(Some((j as i64, end as i64)));
        }
    }
    Ok(None)
}
