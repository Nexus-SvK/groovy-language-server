//! `SignatureHelpProvider` (unit 10).

use super::*;

impl<'a> Nav<'a> {
    /// `SignatureHelpProvider.provideSignatureHelp`.
    pub fn signature_help(&self, line: i64, character: i64) -> R<Value> {
        let empty = json!({"activeParameter": -1, "activeSignature": -1, "signatures": []});
        let Some(file) = self.request else {
            return Ok(empty);
        };
        self.touch(file);
        let Some(offset) = self.node_at(file, line, character)? else {
            return Ok(empty);
        };
        if self.kind(offset) != "ArgumentListExpression" {
            self.check_linked()?;
            return Ok(empty);
        }
        let Some(call) = self.parent(offset) else {
            return Ok(empty);
        };
        if !matches!(
            self.kind(call),
            "MethodCallExpression" | "ConstructorCallExpression" | "StaticMethodCallExpression"
        ) {
            // `(MethodCall) parentNode` throws
            return Err(Unanswered(line!()));
        }
        let expressions = self.children(offset);
        let active = self.active_parameter(line, character, &expressions);
        let (candidates, _) = self.overloads(call)?;
        if candidates.is_empty() {
            self.check_linked()?;
            return Ok(empty);
        }
        let mut signatures = Vec::new();
        for c in &candidates {
            let (label, params, doc) = match &c.def {
                Def::Node(m) => (
                    self.method_text(*m)?,
                    self.param_texts(*m)?,
                    self.node(*m).facts["doc"].as_str(),
                ),
                Def::Unplaced(Unplaced::Method { text, params, .. }) => {
                    (text.clone(), params.clone(), None)
                }
                _ => return Err(Unanswered(line!())),
            };
            let mut sig = json!({
                "label": label,
                "parameters": params.iter().map(|p| json!({"label": p})).collect::<Vec<_>>(),
            });
            if let Some(d) = doc {
                sig["documentation"] = json!({"kind": "markdown", "value": groovydoc_markdown(d)?});
            }
            signatures.push(sig);
        }
        // `indexOf` goes through `equals`: a lazy class-path proxy is never found
        let best = self.best_overload(call, active)?;
        let best_key = match &best {
            Some(b) => self.identity(&b.def)?,
            None => None,
        };
        let mut active_signature = -1i64;
        if let Some(key) = best_key {
            for (i, c) in candidates.iter().enumerate() {
                if self.identity(&c.def)?.as_ref() == Some(&key) {
                    active_signature = i as i64;
                    break;
                }
            }
        }
        self.check_linked()?;
        Ok(json!({
            "activeParameter": active,
            "activeSignature": active_signature,
            "signatures": signatures,
        }))
    }

    /// `getActiveParameter`: the first argument ending at or after the position.
    pub(super) fn active_parameter(&self, line: i64, character: i64, expressions: &[At]) -> i64 {
        for (i, e) in expressions.iter().enumerate() {
            let Some((_, end)) = range(self.node(*e)) else {
                continue;
            };
            if line < end.0 || (line == end.0 && character <= end.1) {
                return i as i64;
            }
        }
        expressions.len() as i64
    }
}
