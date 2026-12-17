//! Unit 5: the diagnostics the Java server publishes after a compile
//! (`GroovyServices.handleErrorCollector`): every syntax-error message of the compile (parse
//! errors and resolution errors alike), grouped by source file.

use groovyls_syntax::ast::Span;

use crate::Compiled;

/// LSP `DiagnosticSeverity`.
pub const ERROR: u8 = 1;
pub const WARNING: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 0-based start line and character, end line and character.
    pub range: [i32; 4],
    pub severity: u8,
    pub message: String,
}

/// `GroovyLanguageServerUtils.createGroovyPosition`: 1-based to 0-based, `-1` column as 0.
fn position(line: i32, column: i32) -> Option<(i32, i32)> {
    if line == -1 {
        return None;
    }
    let column = if column == -1 { 0 } else { column };
    Some((
        (line - 1).max(0).min(line),
        if column > 0 { column - 1 } else { column },
    ))
}

/// `syntaxExceptionToRange`, with the server's fallback to `0:0` when there is no position.
fn range(span: Span) -> [i32; 4] {
    match (
        position(span.line, span.column),
        position(span.last_line, span.last_column),
    ) {
        (Some((l, c)), Some((ll, lc))) => [l, c, ll, lc],
        _ => [0, 0, 0, 0],
    }
}

/// The diagnostics of a compile, per source file, in the order of each file's first error.
pub fn diagnostics(c: &Compiled) -> Vec<(String, Vec<Diagnostic>)> {
    let mut out: Vec<(String, Vec<Diagnostic>)> = Vec::new();
    for e in c.errors.iter().filter(|e| e.kind == "syntax") {
        let d = Diagnostic {
            range: range(e.span.unwrap_or(Span::NONE)),
            severity: if e.fatal { ERROR } else { WARNING },
            message: e.message.clone(),
        };
        match out.iter_mut().find(|(f, _)| *f == e.source) {
            Some((_, list)) => list.push(d),
            None => out.push((e.source.clone(), vec![d])),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_convert_like_the_java_server() {
        assert_eq!(range(Span::new(3, 15, 3, 16)), [2, 14, 2, 15]);
        assert_eq!(range(Span::new(1, -1, 1, 5)), [0, 0, 0, 4]);
        assert_eq!(range(Span::NONE), [0, 0, 0, 0]);
    }
}
