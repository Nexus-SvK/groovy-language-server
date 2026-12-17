//! The iteration order of a `java.util.HashMap` that keys are put into and removed from: by
//! bucket (`(h ^ h >>> 16) & (capacity - 1)`), then by when each key was put in (removing and
//! putting again moves a key to the end of its bucket). The table doubles when the size goes
//! past 3/4 of its capacity and never shrinks.

#[derive(Debug, Clone)]
pub struct JavaMap<K, V> {
    entries: Vec<(K, V, i32, u64)>,
    capacity: usize,
    seq: u64,
}

impl<K: PartialEq, V> Default for JavaMap<K, V> {
    fn default() -> Self {
        JavaMap {
            entries: Vec::new(),
            capacity: 16,
            seq: 0,
        }
    }
}

impl<K: PartialEq, V> JavaMap<K, V> {
    /// `put`: a new key goes last in its bucket; an existing key keeps its place.
    pub fn put(&mut self, key: K, value: V, hash: i32) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.0 == key) {
            e.1 = value;
            return;
        }
        self.seq += 1;
        self.entries.push((key, value, hash, self.seq));
        while self.entries.len() * 4 > self.capacity * 3 {
            self.capacity *= 2;
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let i = self.entries.iter().position(|e| e.0 == *key)?;
        Some(self.entries.remove(i).1)
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.entries.iter().find(|e| e.0 == *key).map(|e| &e.1)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.entries
            .iter_mut()
            .find(|e| e.0 == *key)
            .map(|e| &mut e.1)
    }

    pub fn contains(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    /// The keys and values in iteration order.
    pub fn iter(&self) -> Vec<(&K, &V)> {
        let cap = self.capacity;
        let bucket = |h: i32| {
            let h = h as u32;
            ((h ^ (h >> 16)) as usize) & (cap - 1)
        };
        let mut v: Vec<&(K, V, i32, u64)> = self.entries.iter().collect();
        v.sort_by_key(|e| (bucket(e.2), e.3));
        v.into_iter().map(|e| (&e.0, &e.1)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_by_bucket_then_insertion() {
        let mut m = JavaMap::default();
        m.put("a", 1, 17);
        m.put("b", 2, 0);
        m.put("c", 3, 1);
        let keys: Vec<&str> = m.iter().into_iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, vec!["b", "a", "c"]);
        m.remove(&"a");
        m.put("a", 1, 17);
        let keys: Vec<&str> = m.iter().into_iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, vec!["b", "c", "a"]);
    }
}
