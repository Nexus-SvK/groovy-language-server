//! `FileContentsTracker`: the open documents and which URIs changed since the compilation unit
//! was last updated.

use std::collections::HashSet;

use crate::javamap::JavaMap;
use crate::uri;

#[derive(Debug, Default)]
pub struct Tracker {
    /// URI string as the client sent it (by key) -> text.
    open: JavaMap<String, (String, String)>,
    /// Keys of the changed URIs.
    changed: HashSet<String>,
}

/// `Positions.getOffset`: the UTF-16 offset of an LSP position, or -1 when the line is past the
/// end (Java loops forever there; ADR-011).
pub fn offset(text: &str, line: i64, character: i64) -> i64 {
    let mut index = 0i64;
    if line > 0 {
        let mut lines = 0;
        let mut found = false;
        for unit in text.encode_utf16() {
            index += 1;
            if unit == u16::from(b'\n') {
                lines += 1;
                if lines == line {
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return -1;
        }
    }
    index + character
}

impl Tracker {
    fn hash(u: &str) -> i32 {
        groovyls_resolve::java::file_uri_hash(uri::raw_path(u))
    }

    /// The open URIs (as sent), in `HashMap` order.
    pub fn open_uris(&self) -> Vec<String> {
        self.open
            .iter()
            .into_iter()
            .map(|(_, (u, _))| u.clone())
            .collect()
    }

    pub fn is_open(&self, u: &str) -> bool {
        self.open.contains(&uri::key(u))
    }

    pub fn text(&self, u: &str) -> Option<&str> {
        self.open.get(&uri::key(u)).map(|(_, t)| t.as_str())
    }

    pub fn changed(&self) -> &HashSet<String> {
        &self.changed
    }

    pub fn reset_changed(&mut self) {
        self.changed.clear();
    }

    pub fn force_changed(&mut self, u: &str) {
        self.changed.insert(uri::key(u));
    }

    pub fn did_open(&mut self, u: &str, text: &str) {
        let k = uri::key(u);
        self.open
            .put(k.clone(), (u.to_owned(), text.to_owned()), Self::hash(u));
        self.changed.insert(k);
    }

    /// `didChange` with its first content change. `false` when Java would throw (an offset
    /// outside the text): nothing changes and nothing is compiled.
    pub fn did_change(&mut self, u: &str, change: &serde_json::Value) -> bool {
        let k = uri::key(u);
        let Some(text) = change.get("text").and_then(|t| t.as_str()) else {
            return false;
        };
        let new_text = match change.get("range").filter(|r| !r.is_null()) {
            None => text.to_owned(),
            Some(range) => {
                let Some(old) = self.open.get(&k).map(|(_, t)| t.clone()) else {
                    return false; // oldText is null: NullPointerException
                };
                let pos = |p: &serde_json::Value| {
                    offset(
                        &old,
                        p["line"].as_i64().unwrap_or(0),
                        p["character"].as_i64().unwrap_or(0),
                    )
                };
                let (start, end) = (pos(&range["start"]), pos(&range["end"]));
                let units: Vec<u16> = old.encode_utf16().collect();
                let len = units.len() as i64;
                if start < 0 || end < 0 || start > len || end > len {
                    return false; // StringIndexOutOfBoundsException
                }
                let mut out: Vec<u16> = units[..start as usize].to_vec();
                out.extend(text.encode_utf16());
                out.extend_from_slice(&units[end as usize..]);
                String::from_utf16_lossy(&out)
            }
        };
        let hash = Self::hash(u);
        let shown = self
            .open
            .get(&k)
            .map_or_else(|| u.to_owned(), |(s, _)| s.clone());
        self.open.put(k.clone(), (shown, new_text), hash);
        self.changed.insert(k);
        true
    }

    pub fn did_close(&mut self, u: &str) {
        let k = uri::key(u);
        self.open.remove(&k);
        self.changed.insert(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_count_utf16_units() {
        assert_eq!(offset("ab\ncd", 1, 1), 4);
        assert_eq!(offset("ab\ncd", 0, 5), 5);
        assert_eq!(offset("ab", 3, 0), -1);
        assert_eq!(offset("😀\nx", 1, 0), 3);
    }
}
