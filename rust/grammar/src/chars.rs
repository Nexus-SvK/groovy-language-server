//! The `java.lang.Character` classes Groovy's lexer predicates use, as Java 21 (the oracle JDK,
//! ADR-014) defines them: code point ranges extracted by `oracle/CharTables.java` into
//! `data/chars.json.gz`.

use std::io::Read;
use std::sync::OnceLock;

use serde_json::Value;

static CHARS: &[u8] = include_bytes!("../data/chars.json.gz");

struct Tables {
    identifier_start: Vec<(i32, i32)>,
    identifier_part: Vec<(i32, i32)>,
    identifier_ignorable: Vec<(i32, i32)>,
    upper_case: Vec<(i32, i32)>,
}

fn ranges(v: &Value) -> Vec<(i32, i32)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let a = i32::try_from(r.get(0)?.as_i64()?).ok()?;
            let b = i32::try_from(r.get(1)?.as_i64()?).ok()?;
            Some((a, b))
        })
        .collect()
}

fn load() -> Tables {
    let mut text = String::new();
    let parsed: Option<Value> = flate2::read::GzDecoder::new(CHARS)
        .read_to_string(&mut text)
        .ok()
        .and_then(|_| serde_json::from_str(&text).ok());
    let v = parsed.unwrap_or(Value::Null);
    Tables {
        identifier_start: ranges(&v["javaIdentifierStart"]),
        identifier_part: ranges(&v["javaIdentifierPart"]),
        identifier_ignorable: ranges(&v["identifierIgnorable"]),
        upper_case: ranges(&v["upperCase"]),
    }
}

fn tables() -> &'static Tables {
    static CELL: OnceLock<Tables> = OnceLock::new();
    CELL.get_or_init(load)
}

fn contains(ranges: &[(i32, i32)], cp: i32) -> bool {
    let i = ranges.partition_point(|&(_, b)| b < cp);
    ranges.get(i).is_some_and(|&(a, _)| a <= cp)
}

/// `Character.isJavaIdentifierStart(int)`.
pub fn is_java_identifier_start(cp: i32) -> bool {
    contains(&tables().identifier_start, cp)
}

/// `Character.isJavaIdentifierPart(int)`.
pub fn is_java_identifier_part(cp: i32) -> bool {
    contains(&tables().identifier_part, cp)
}

/// `Character.isIdentifierIgnorable(int)`.
pub fn is_identifier_ignorable(cp: i32) -> bool {
    contains(&tables().identifier_ignorable, cp)
}

/// `Character.isUpperCase(int)`.
pub fn is_upper_case(cp: i32) -> bool {
    contains(&tables().upper_case, cp)
}

/// `Character.toCodePoint(char, char)` on any two chars (no surrogate check).
pub fn to_code_point(high: i32, low: i32) -> i32 {
    let (high, low) = (high & 0xFFFF, low & 0xFFFF);
    ((high << 10) + low).wrapping_add(0x10000 - (0xD800 << 10) - 0xDC00)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_like_java() {
        assert!(is_java_identifier_start('a' as i32));
        assert!(is_java_identifier_start('$' as i32));
        assert!(!is_java_identifier_start('1' as i32));
        assert!(is_java_identifier_part('1' as i32));
        assert!(is_identifier_ignorable(0x200B));
        assert!(is_upper_case('É' as i32));
        assert!(!is_upper_case('é' as i32));
        assert_eq!(to_code_point(0xD835, 0xDC9C), 0x1D49C);
    }
}
