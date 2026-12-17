//! Java behavior the compile order depends on: `String.hashCode`, `Path.toUri`,
//! `java.net.URI.hashCode` and the iteration order of a `java.util.HashMap`.
//!
//! The Java server keeps open documents in a `HashMap<URI, String>` and adds them to the
//! compilation unit in its iteration order (`FileContentsTracker`, `CompilationUnitFactory`).

/// `String.hashCode()`: over UTF-16 code units.
pub fn string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
}

/// The raw path `Path.toUri()` gives on Unix: bytes outside the URI path characters are
/// percent-encoded (upper-case hex), a directory gets a trailing `/`.
pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-_.!~*'()/:@&=+$,;".contains(&b);
        if keep {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `URI.hashCode()` of a `file:` URI with no host, query or fragment (`file:///path`).
pub fn file_uri_hash(raw_path: &str) -> i32 {
    let scheme = "file"
        .chars()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32));
    let path_hash = if raw_path.contains('%') {
        normalized_hash(raw_path)
    } else {
        string_hash(raw_path)
    };
    scheme.wrapping_mul(127).wrapping_add(path_hash)
}

/// `URI.normalizedHash`: percent-escapes hash with their hex digits upper-cased.
fn normalized_hash(s: &str) -> i32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut h = 0i32;
    let mut i = 0;
    while i < units.len() {
        let c = units[i];
        h = h.wrapping_mul(31).wrapping_add(i32::from(c));
        if c == u16::from(b'%') {
            for &unit in units.iter().skip(i + 1).take(2) {
                let d = char::from_u32(u32::from(unit))
                    .map_or(unit, |ch| ch.to_ascii_uppercase() as u16);
                h = h.wrapping_mul(31).wrapping_add(i32::from(d));
            }
            i += 2;
        }
        i += 1;
    }
    h
}

/// The order a `java.util.HashMap` with default settings iterates keys inserted in the given
/// order with the given hashes: by bucket (`(h ^ h >>> 16) & (capacity - 1)`), then insertion
/// order within a bucket. Capacity starts at 16 and doubles whenever the size exceeds 3/4 of it
/// (removals never shrink it); `peak` is the largest size the map reached.
pub fn hash_map_order(hashes: &[i32], peak: usize) -> Vec<usize> {
    let mut capacity = 16usize;
    while peak * 4 > capacity * 3 {
        capacity *= 2;
    }
    let bucket = |h: i32| {
        let h = h as u32;
        ((h ^ (h >> 16)) as usize) & (capacity - 1)
    };
    let mut order: Vec<usize> = (0..hashes.len()).collect();
    order.sort_by_key(|&i| bucket(hashes[i]));
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_hash_matches_java() {
        assert_eq!(string_hash(""), 0);
        assert_eq!(string_hash("a"), 97);
        assert_eq!(string_hash("hello"), 99_162_322);
        // "file" in Java: 3143036
        assert_eq!(string_hash("file"), 3_143_036);
    }

    #[test]
    fn paths_are_encoded_like_path_to_uri() {
        assert_eq!(encode_path("/a b/c"), "/a%20b/c");
        assert_eq!(encode_path("/é"), "/%C3%A9");
    }

    #[test]
    fn hash_map_orders_by_bucket_then_insertion() {
        // 17 and 1 share bucket 1 in a 16-slot table; 0 comes first.
        assert_eq!(hash_map_order(&[17, 0, 1], 3), vec![1, 0, 2]);
    }
}
