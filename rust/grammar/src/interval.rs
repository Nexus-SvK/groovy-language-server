//! `org.antlr.v4.runtime.misc.IntervalSet`: sorted, disjoint, closed intervals of ints.

use std::fmt;

/// ANTLR's `Token.EOF`.
pub const EOF: i32 = -1;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IntervalSet {
    /// `(a, b)` with `a <= b`, sorted, kept as `IntervalSet.add` leaves them.
    pub intervals: Vec<(i32, i32)>,
}

fn adjacent(x: (i32, i32), y: (i32, i32)) -> bool {
    i64::from(x.0) == i64::from(y.1) + 1 || i64::from(x.1) == i64::from(y.0) - 1
}

fn disjoint(x: (i32, i32), y: (i32, i32)) -> bool {
    let before = x.0 < y.0 && x.1 < y.0;
    let after = x.0 > y.1;
    before || after
}

fn union(x: (i32, i32), y: (i32, i32)) -> (i32, i32) {
    (x.0.min(y.0), x.1.max(y.1))
}

impl IntervalSet {
    pub fn of(a: i32, b: i32) -> Self {
        let mut s = IntervalSet::default();
        s.add(a, b);
        s
    }

    /// `IntervalSet.add(Interval)`, merging as Java does (the merge loop keeps comparing against
    /// the first union, not the growing one).
    pub fn add(&mut self, a: i32, b: i32) {
        if b < a {
            return;
        }
        let addition = (a, b);
        let mut i = 0;
        while i < self.intervals.len() {
            let r = self.intervals[i];
            if addition == r {
                return;
            }
            if adjacent(addition, r) || !disjoint(addition, r) {
                let bigger = union(addition, r);
                self.intervals[i] = bigger;
                while i + 1 < self.intervals.len() {
                    let next = self.intervals[i + 1];
                    if !adjacent(bigger, next) && disjoint(bigger, next) {
                        break;
                    }
                    self.intervals.remove(i + 1);
                    self.intervals[i] = union(bigger, next);
                }
                return;
            }
            if addition.0 < r.0 && addition.1 < r.0 {
                self.intervals.insert(i, addition);
                return;
            }
            i += 1;
        }
        self.intervals.push(addition);
    }

    pub fn add_all(&mut self, other: &IntervalSet) {
        for &(a, b) in &other.intervals {
            self.add(a, b);
        }
    }

    /// Number of elements.
    pub fn size(&self) -> i64 {
        self.intervals
            .iter()
            .map(|&(a, b)| i64::from(b) - i64::from(a) + 1)
            .sum()
    }

    pub fn contains(&self, x: i32) -> bool {
        self.intervals.iter().any(|&(a, b)| a <= x && x <= b)
    }

    pub fn is_empty(&self) -> bool {
        self.intervals.is_empty()
    }

    /// `getMinElement()`; `None` for an empty set (Java: `INVALID_TYPE`).
    pub fn min_element(&self) -> Option<i32> {
        self.intervals.first().map(|&(a, _)| a)
    }
}

/// `IntervalSet.toString()` (elements not chars).
impl fmt::Display for IntervalSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.intervals.is_empty() {
            return f.write_str("{}");
        }
        let braces = self.size() > 1;
        if braces {
            f.write_str("{")?;
        }
        for (i, &(a, b)) in self.intervals.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            if a == b {
                if a == EOF {
                    f.write_str("<EOF>")?;
                } else {
                    write!(f, "{a}")?;
                }
            } else {
                write!(f, "{a}..{b}")?;
            }
        }
        if braces {
            f.write_str("}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_merge_and_print_like_antlr() {
        let mut s = IntervalSet::default();
        s.add(5, 5);
        s.add(1, 2);
        s.add(3, 3);
        assert_eq!(s.to_string(), "{1..3, 5}");
        s.add(4, 4);
        assert_eq!(s.intervals, vec![(1, 5)]);
        assert_eq!(IntervalSet::of(7, 7).to_string(), "7");
        assert_eq!(IntervalSet::of(EOF, EOF).to_string(), "<EOF>");
    }

    #[test]
    fn merge_compares_against_the_first_union() {
        // [1..2] [4..4] [6..6]; adding 3 unions to 1..3, merges 4 (adjacent to 1..3) into 1..4,
        // then checks 6 against 1..3: not adjacent, so it stays.
        let mut s = IntervalSet::default();
        s.add(1, 2);
        s.add(4, 4);
        s.add(6, 6);
        s.add(3, 3);
        assert_eq!(s.intervals, vec![(1, 4), (6, 6)]);
    }
}
