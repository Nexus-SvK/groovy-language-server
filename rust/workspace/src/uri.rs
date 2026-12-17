//! File URIs as the Java server handles them. `java.net.URI` equality ignores the difference
//! between `file:/p` (what `File.toURI()` gives for files read from disk) and `file:///p` (what
//! clients send), so URIs are compared by their decoded path.

use std::path::{Path, PathBuf};

/// The decoded path of a `file:` URI; `None` for other schemes.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file:")?;
    let rest = rest.strip_prefix("//").map_or(rest, |r| {
        // an authority: `file:///p` has an empty one
        r.find('/').map_or("", |i| &r[i..])
    });
    Some(PathBuf::from(decode(rest)))
}

/// A key equal for URIs `java.net.URI.equals` treats as equal.
pub fn key(uri: &str) -> String {
    path_of(uri).map_or_else(|| uri.to_owned(), |p| p.to_string_lossy().into_owned())
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `File.toURI().toString()`: `file:` and the encoded absolute path.
pub fn file_uri(path: &Path) -> String {
    format!(
        "file:{}",
        groovyls_resolve::java::encode_path(&path.to_string_lossy())
    )
}

/// The raw path of a client URI (for `URI.hashCode`).
pub fn raw_path(uri: &str) -> &str {
    let rest = uri.strip_prefix("file:").unwrap_or(uri);
    rest.strip_prefix("//")
        .map_or(rest, |r| r.find('/').map_or("", |i| &r[i..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_compare_by_path() {
        assert_eq!(
            key("file:///tmp/a%20b/X.groovy"),
            key("file:/tmp/a b/X.groovy")
        );
        assert_eq!(
            file_uri(Path::new("/tmp/a b/X.groovy")),
            "file:/tmp/a%20b/X.groovy"
        );
        assert_eq!(raw_path("file:///tmp/x"), "/tmp/x");
    }
}
