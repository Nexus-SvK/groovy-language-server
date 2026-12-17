//! Converts tree-sitter positions (0-based rows, byte columns) to Groovy's (1-based lines,
//! 1-based columns, exclusive last column).
//!
//! Groovy mixes two counts, and so do we: a token's start column counts code points (ANTLR's
//! character stream), while a node's last column is its last token's start column plus that
//! token's length in UTF-16 units (Java's `String.length()`). So `"😀😀"` starting at column 19
//! ends at 25, and the next token on the line, two code points later, also starts at 25.

use crate::ast::Span;

pub struct Positions<'a> {
    text: &'a str,
    line_starts: Vec<usize>,
}

impl<'a> Positions<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Positions { text, line_starts }
    }

    /// Groovy (line, column) of a byte offset.
    pub fn at(&self, byte: usize) -> (i32, i32) {
        let row = self
            .line_starts
            .partition_point(|&s| s <= byte)
            .saturating_sub(1);
        let start = self.line_starts[row];
        let column = self.text.get(start..byte).map_or(0, |s| s.chars().count());
        (to_i32(row + 1), to_i32(column + 1))
    }

    /// Groovy's span of a node: start of its first token to the end of its last token.
    pub fn span(&self, node: tree_sitter::Node) -> Span {
        let (line, column) = self.at(node.start_byte());
        let (last_line, last_column) = self.end_of(last_leaf(node));
        Span {
            line,
            column,
            last_line,
            last_column,
        }
    }

    /// Span of one lexer token covering the bytes `start..end`.
    pub fn token(&self, start: usize, end: usize) -> Span {
        let (line, column) = self.at(start);
        let text = self.text.get(start..end).unwrap_or_default();
        let (last_line, last_column) = match text.rfind('\n') {
            Some(i) => (
                line + to_i32(text.matches('\n').count()),
                to_i32(text[i + 1..].encode_utf16().count() + 1),
            ),
            None => (line, column + to_i32(text.encode_utf16().count())),
        };
        Span {
            line,
            column,
            last_line,
            last_column,
        }
    }

    /// Span of a GString token: Groovy ends it at its start column plus its whole length, even
    /// when it spans lines.
    pub fn gstring_token(&self, start: usize, end: usize) -> Span {
        let (line, column) = self.at(start);
        let text = self.text.get(start..end).unwrap_or_default();
        Span {
            line,
            column,
            last_line: line,
            last_column: column + to_i32(text.encode_utf16().count()),
        }
    }

    /// Where Groovy says a token ends: its start column plus its UTF-16 length, or, for a token
    /// spanning lines, the UTF-16 length of its last line plus one.
    pub fn end_of(&self, token: tree_sitter::Node) -> (i32, i32) {
        let (line, column) = self.at(token.start_byte());
        let text = self.text(token);
        match text.rfind('\n') {
            Some(i) => {
                let lines = text.matches('\n').count();
                let tail = text[i + 1..].encode_utf16().count();
                (line + to_i32(lines), to_i32(tail + 1))
            }
            None => (line, column + to_i32(text.encode_utf16().count())),
        }
    }

    /// The source text from `byte` to the end.
    pub fn rest(&self, byte: usize) -> &'a str {
        self.text.get(byte..).unwrap_or_default()
    }

    pub fn text(&self, node: tree_sitter::Node) -> &'a str {
        self.text.get(node.byte_range()).unwrap_or_default()
    }
}

/// The last token of a node: its last descendant without children.
/// A string literal without interpolation is one token for Groovy's lexer.
fn last_leaf(node: tree_sitter::Node) -> tree_sitter::Node {
    let mut n = node;
    while n.child_count() > 0 && !is_single_token(n) {
        match n.child(n.child_count() - 1) {
            Some(c) => n = c,
            None => break,
        }
    }
    n
}

fn is_single_token(n: tree_sitter::Node) -> bool {
    if n.kind() != "string_literal" {
        return false;
    }
    let mut cursor = n.walk();
    let interpolated = n
        .named_children(&mut cursor)
        .any(|c| c.kind().starts_with("gstring_"));
    !interpolated
}

fn to_i32(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_columns_count_code_points_and_tabs_count_one() {
        let p = Positions::new("ab\n\tc😀d\n");
        assert_eq!(p.at(0), (1, 1));
        assert_eq!(p.at(3), (2, 1));
        assert_eq!(p.at(4), (2, 2));
        // after the emoji (4 bytes, one code point)
        assert_eq!(p.at(9), (2, 4));
        assert_eq!(p.at(11), (3, 1));
    }
}
