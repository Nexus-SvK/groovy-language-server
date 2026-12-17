//! Enum constants with a body (`BLUE { String code() { "b" } }`), which the tree-sitter grammar
//! does not parse. Their bodies are blanked out before parsing, and each body is parsed on its
//! own as a class body placed at its original line and column.

/// Replaces every enum constant body with spaces (newlines kept, so lines and columns stay) and
/// returns the masked text with each body's byte range in the original.
pub fn mask_constant_bodies(text: &str) -> (String, Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    let mut bodies = Vec::new();
    let mut i = 0;
    while let Some(found) = find_word(text, "enum", i) {
        i = found + 4;
        // The enum's `{`.
        let Some(open) = next_code_char(text, i, b'{') else {
            break;
        };
        let mut j = open + 1;
        // Constants come first: `NAME`, `NAME(args)`, `NAME { body }`, separated by commas,
        // until `;` or the closing `}`, or a member that is not a constant.
        let mut expect_constant = true;
        while j < bytes.len() {
            j = skip_space_and_comments(text, j);
            let Some(&c) = bytes.get(j) else { break };
            if c == b'}' || c == b';' {
                break;
            }
            if c == b'@' {
                // An annotation on a constant: `@A` or `@A(...)`.
                j = skip_identifier(text, j + 1);
                j = skip_space_and_comments(text, j);
                if bytes.get(j) == Some(&b'(') {
                    j = matching(text, j, b'(', b')').map_or(bytes.len(), |e| e + 1);
                }
                continue;
            }
            if !expect_constant || !(c.is_ascii_alphabetic() || c == b'_' || c == b'$') {
                break;
            }
            let after_name = skip_identifier(text, j);
            let mut k = skip_space_and_comments(text, after_name);
            if bytes.get(k) == Some(&b'(') {
                k = matching(text, k, b'(', b')').map_or(bytes.len(), |e| e + 1);
                k = skip_space_and_comments(text, k);
            }
            if bytes.get(k) == Some(&b'{') {
                let Some(end) = matching(text, k, b'{', b'}') else {
                    break;
                };
                bodies.push((k, end + 1));
                k = skip_space_and_comments(text, end + 1);
            }
            j = k;
            if bytes.get(j) == Some(&b',') {
                j += 1;
                expect_constant = true;
            } else {
                expect_constant = false;
            }
        }
        i = j;
    }
    let mut masked = text.to_owned();
    for &(start, end) in bodies.iter().rev() {
        let blank: String = text[start..end]
            .chars()
            .map(|c| if c == '\n' { '\n' } else { ' ' })
            .collect();
        masked.replace_range(start..end, &blank);
    }
    // Blanking a multi-byte character with one space shortens the text, so keep the original
    // byte positions of the bodies by blanking byte for byte instead when that happened.
    if masked.len() != text.len() {
        masked = text.to_owned();
        for &(start, end) in &bodies {
            let blank: String = text[start..end]
                .bytes()
                .map(|b| if b == b'\n' { '\n' } else { ' ' })
                .collect();
            masked.replace_range(start..end, &blank);
        }
    }
    (masked, bodies)
}

/// A text where only the body at `start..end` survives, preceded by `class _` early in the
/// file, every other character blanked: lowered on its own, its positions are the original's.
pub fn isolate_body(text: &str, start: usize, end: usize) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        if (start..end).contains(&i) || c == '\n' {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    // One space per character keeps code-point columns; put the class header at the start.
    let header = "class _";
    if out.len() > header.len() && out[..header.len()].chars().all(|c| c == ' ') {
        out.replace_range(..header.len(), header);
    }
    out
}

fn find_word(text: &str, word: &str, from: usize) -> Option<usize> {
    let mut i = from;
    while let Some(off) = text.get(i..)?.find(word) {
        let at = i + off;
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        let boundary =
            |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$'));
        if boundary(before) && boundary(after) {
            return Some(at);
        }
        i = at + word.len();
    }
    None
}

fn next_code_char(text: &str, from: usize, wanted: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        i = skip_space_and_comments(text, i);
        match bytes.get(i)? {
            &c if c == wanted => return Some(i),
            b'"' | b'\'' => i = skip_string(text, i),
            _ => i += 1,
        }
    }
    None
}

fn skip_identifier(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric()
            || bytes[i] == b'_'
            || bytes[i] == b'$'
            || bytes[i] == b'.'
            || bytes[i] >= 0x80)
    {
        i += 1;
    }
    i
}

fn skip_space_and_comments(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = from;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if text[i..].starts_with("//") {
            i = text[i..].find('\n').map_or(bytes.len(), |e| i + e);
        } else if text[i..].starts_with("/*") {
            i = text[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |e| i + 2 + e + 2);
        } else {
            return i;
        }
    }
}

fn skip_string(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[from];
    let triple = text[from..].starts_with(if quote == b'"' { "\"\"\"" } else { "'''" });
    let mut i = from + if triple { 3 } else { 1 };
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if triple {
            if text[i..].starts_with(if quote == b'"' { "\"\"\"" } else { "'''" }) {
                return i + 3;
            }
        } else if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// The index of the bracket that closes the one at `open`, skipping strings and comments.
fn matching(text: &str, open: usize, left: u8, right: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        i = if bytes[i] == b'/' {
            skip_space_and_comments(text, i)
        } else {
            i
        };
        let Some(&c) = bytes.get(i) else { break };
        match c {
            b'"' | b'\'' => {
                i = skip_string(text, i);
                continue;
            }
            c if c == left => depth += 1,
            c if c == right => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_only_constant_bodies() {
        let text = "enum C {\n  A, B('x') { int f() { 1 } }, D\n  int g() { 2 }\n}\n";
        let (masked, bodies) = mask_constant_bodies(text);
        assert_eq!(bodies.len(), 1);
        assert_eq!(&text[bodies[0].0..bodies[0].1], "{ int f() { 1 } }");
        assert!(masked.contains("B('x')                  , D"));
        assert!(masked.contains("int g() { 2 }"));
        assert_eq!(masked.len(), text.len());
    }

    #[test]
    fn isolated_body_keeps_its_place() {
        let text = "enum C {\n  B { int f() { 1 } }\n}\n";
        let (_, bodies) = mask_constant_bodies(text);
        let iso = isolate_body(text, bodies[0].0, bodies[0].1);
        assert!(iso.starts_with("class _"));
        assert_eq!(iso.lines().nth(1), Some("    { int f() { 1 } }"));
    }
}
