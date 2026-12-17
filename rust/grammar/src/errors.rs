//! Unit 5e: the syntax errors Groovy's `AstBuilder` collects while building the parse tree, as
//! the Java server keeps them (`LanguageServerErrorCollector` never stops at the first one).
//!
//! Each error a listener gets becomes `new SyntaxException(msg, line, column + 1)` (one column
//! wide, not fatal). When the parse ends with a lexer `GroovySyntaxError`, `convertException`
//! adds it as a fatal `SyntaxException` at its own position. Any other ending (the
//! `ParseCancellationException` of a parse error) is collected as an `ExceptionMessage`, which
//! the server does not publish.

use crate::lexer::LexError;
use crate::parser::{self, Outcome, Unwind};

/// A `SyntaxException` as the server publishes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// `getMessage()`: the message with Groovy's ` @ line L, column C.` suffix.
    pub message: String,
    pub line: i32,
    pub column: i32,
    pub last_line: i32,
    pub last_column: i32,
    pub fatal: bool,
}

impl SyntaxError {
    fn new(message: &str, line: i32, column: i32, fatal: bool) -> Self {
        SyntaxError {
            message: format!("{message} @ line {line}, column {column}."),
            line,
            column,
            last_line: line,
            last_column: column + 1,
            fatal,
        }
    }
}

/// What building the parse tree gave.
pub struct Cst {
    /// The syntax errors collected, in order.
    pub errors: Vec<SyntaxError>,
    /// Whether Groovy built an AST: the parse succeeded and no `AstBuilder` check stopped it.
    /// Errors may come with an AST (`AstBuilder` collects some without stopping).
    pub parsed: bool,
}

/// Parses `text` as `AstBuilder.buildCST` does and returns the syntax errors it collects.
pub fn build_cst(text: &str) -> Result<Cst, String> {
    let g = crate::grammar()?;
    let info = parser::info()?;
    let p = parser::parse(g, info, text);
    let mut errors: Vec<SyntaxError> = p
        .parser
        .all_errors()
        .iter()
        .map(|e| {
            SyntaxError::new(
                e.message.as_deref().unwrap_or("null"),
                e.line,
                e.column,
                false,
            )
        })
        .collect();
    if let Some(last) = p.phases.last()
        && let Outcome::Failed(Unwind::Fatal(LexError::Syntax {
            message,
            line,
            column,
        })) = &last.outcome
    {
        errors.push(SyntaxError::new(message, *line, *column, true));
    }
    // AstBuilder's own checks run on a parse tree built without errors; the errors it collects
    // without stopping leave the AST in place
    if let Some(root) = p.tree
        && errors.is_empty()
    {
        let checked = crate::ast_checks::check(&p.parser, root);
        errors.extend(checked.errors);
        return Ok(Cst {
            errors,
            parsed: !checked.stopped,
        });
    }
    Ok(Cst {
        errors,
        parsed: p.tree.is_some(),
    })
}
