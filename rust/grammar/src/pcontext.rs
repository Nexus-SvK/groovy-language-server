//! The fork's `PredictionContext` (empty local, empty full, singleton, array) with its `join`
//! and `appendContext`. Equality is structural, except that the two empty contexts are distinct
//! objects. Java returns existing objects where it can; results here are structurally the same.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

pub const EMPTY_FULL_STATE_KEY: i32 = i32::MAX;

#[derive(Debug)]
pub enum Kind {
    EmptyLocal,
    EmptyFull,
    Singleton { parent: Pc, ret: i32 },
    Array { parents: Vec<Pc>, rets: Vec<i32> },
}

#[derive(Debug)]
pub struct Node {
    pub kind: Kind,
    hash: u64,
}

#[derive(Debug, Clone)]
pub struct Pc(pub Rc<Node>);

impl PartialEq for Pc {
    fn eq(&self, other: &Pc) -> bool {
        if Rc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        if self.0.hash != other.0.hash {
            return false;
        }
        match (&self.0.kind, &other.0.kind) {
            (Kind::EmptyLocal, Kind::EmptyLocal) | (Kind::EmptyFull, Kind::EmptyFull) => true,
            (Kind::Singleton { parent: a, ret: x }, Kind::Singleton { parent: b, ret: y }) => {
                x == y && a == b
            }
            (
                Kind::Array {
                    parents: a,
                    rets: x,
                },
                Kind::Array {
                    parents: b,
                    rets: y,
                },
            ) => x == y && a == b,
            _ => false,
        }
    }
}

impl Eq for Pc {}

impl Hash for Pc {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.hash);
    }
}

fn mix(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(0x100000001b3).rotate_left(17)
}

impl Pc {
    fn make(kind: Kind) -> Pc {
        let hash = match &kind {
            Kind::EmptyLocal => 1,
            Kind::EmptyFull => 2,
            Kind::Singleton { parent, ret } => mix(mix(7, parent.0.hash), *ret as u64),
            Kind::Array { parents, rets } => {
                let mut h = 11u64;
                for p in parents {
                    h = mix(h, p.0.hash);
                }
                for r in rets {
                    h = mix(h, *r as u64);
                }
                h
            }
        };
        Pc(Rc::new(Node { kind, hash }))
    }

    pub fn empty_local() -> Pc {
        thread_local!(static E: Pc = Pc::make(Kind::EmptyLocal));
        E.with(Clone::clone)
    }

    pub fn empty_full() -> Pc {
        thread_local!(static E: Pc = Pc::make(Kind::EmptyFull));
        E.with(Clone::clone)
    }

    fn singleton(parent: Pc, ret: i32) -> Pc {
        Pc::make(Kind::Singleton { parent, ret })
    }

    fn array(parents: Vec<Pc>, rets: Vec<i32>) -> Pc {
        Pc::make(Kind::Array { parents, rets })
    }

    pub fn is_empty(&self) -> bool {
        matches!(self.0.kind, Kind::EmptyLocal | Kind::EmptyFull)
    }

    pub fn is_empty_local(&self) -> bool {
        matches!(self.0.kind, Kind::EmptyLocal)
    }

    pub fn has_empty(&self) -> bool {
        match &self.0.kind {
            Kind::EmptyLocal | Kind::EmptyFull => true,
            Kind::Singleton { .. } => false,
            Kind::Array { rets, .. } => rets.last() == Some(&EMPTY_FULL_STATE_KEY),
        }
    }

    pub fn size(&self) -> usize {
        match &self.0.kind {
            Kind::EmptyLocal | Kind::EmptyFull => 0,
            Kind::Singleton { .. } => 1,
            Kind::Array { rets, .. } => rets.len(),
        }
    }

    pub fn return_state(&self, i: usize) -> i32 {
        match &self.0.kind {
            Kind::Singleton { ret, .. } => *ret,
            Kind::Array { rets, .. } => rets[i],
            _ => EMPTY_FULL_STATE_KEY,
        }
    }

    pub fn parent(&self, i: usize) -> Pc {
        match &self.0.kind {
            Kind::Singleton { parent, .. } => parent.clone(),
            Kind::Array { parents, .. } => parents[i].clone(),
            _ => self.clone(),
        }
    }

    pub fn find_return_state(&self, ret: i32) -> Option<usize> {
        match &self.0.kind {
            Kind::Singleton { ret: r, .. } => (*r == ret).then_some(0),
            Kind::Array { rets, .. } => rets.binary_search(&ret).ok(),
            _ => None,
        }
    }

    pub fn get_child(&self, ret: i32) -> Pc {
        Pc::singleton(self.clone(), ret)
    }

    fn add_empty(&self) -> Pc {
        match &self.0.kind {
            Kind::EmptyLocal | Kind::EmptyFull => self.clone(),
            Kind::Singleton { parent, ret } => Pc::array(
                vec![parent.clone(), Pc::empty_full()],
                vec![*ret, EMPTY_FULL_STATE_KEY],
            ),
            Kind::Array { parents, rets } => {
                if self.has_empty() {
                    return self.clone();
                }
                let mut p = parents.clone();
                let mut r = rets.clone();
                p.push(Pc::empty_full());
                r.push(EMPTY_FULL_STATE_KEY);
                Pc::array(p, r)
            }
        }
    }

    /// `PredictionContext.join`.
    pub fn join(c0: &Pc, c1: &Pc) -> Pc {
        if Rc::ptr_eq(&c0.0, &c1.0) {
            return c0.clone();
        }
        if c0.is_empty() {
            return if c0.is_empty_local() {
                c0.clone()
            } else {
                c1.add_empty()
            };
        } else if c1.is_empty() {
            return if c1.is_empty_local() {
                c1.clone()
            } else {
                c0.add_empty()
            };
        }
        let (n0, n1) = (c0.size(), c1.size());
        if n0 == 1 && n1 == 1 && c0.return_state(0) == c1.return_state(0) {
            let merged = Pc::join(&c0.parent(0), &c1.parent(0));
            if merged == c0.parent(0) {
                return c0.clone();
            } else if merged == c1.parent(0) {
                return c1.clone();
            }
            return merged.get_child(c0.return_state(0));
        }
        let mut parents = Vec::with_capacity(n0 + n1);
        let mut rets = Vec::with_capacity(n0 + n1);
        let (mut l, mut r) = (0, 0);
        let (mut can_left, mut can_right) = (true, true);
        while l < n0 && r < n1 {
            let (a, b) = (c0.return_state(l), c1.return_state(r));
            if a == b {
                let p = Pc::join(&c0.parent(l), &c1.parent(r));
                can_left = can_left && p == c0.parent(l);
                can_right = can_right && p == c1.parent(r);
                parents.push(p);
                rets.push(a);
                l += 1;
                r += 1;
            } else if a < b {
                parents.push(c0.parent(l));
                rets.push(a);
                can_right = false;
                l += 1;
            } else {
                parents.push(c1.parent(r));
                rets.push(b);
                can_left = false;
                r += 1;
            }
        }
        while l < n0 {
            parents.push(c0.parent(l));
            rets.push(c0.return_state(l));
            l += 1;
            can_right = false;
        }
        while r < n1 {
            parents.push(c1.parent(r));
            rets.push(c1.return_state(r));
            r += 1;
            can_left = false;
        }
        if can_left {
            return c0.clone();
        } else if can_right {
            return c1.clone();
        }
        match parents.len() {
            0 => Pc::empty_full(),
            1 => Pc::singleton(parents.remove(0), rets[0]),
            _ => Pc::array(parents, rets),
        }
    }

    /// `appendContext(int)`: empty contexts get a child; others append `EMPTY_FULL.getChild`.
    pub fn append_context_state(&self, ret: i32) -> Pc {
        if self.is_empty() {
            return self.get_child(ret);
        }
        self.append_context(&Pc::empty_full().get_child(ret))
    }

    /// `appendContext(PredictionContext suffix)`.
    pub fn append_context(&self, suffix: &Pc) -> Pc {
        match &self.0.kind {
            Kind::EmptyLocal | Kind::EmptyFull => suffix.clone(),
            Kind::Singleton { parent, ret } => parent.append_context(suffix).get_child(*ret),
            Kind::Array { .. } => {
                let mut visited = HashMap::new();
                append_array(self, suffix, &mut visited)
            }
        }
    }
}

fn append_array(context: &Pc, suffix: &Pc, visited: &mut HashMap<*const Node, Pc>) -> Pc {
    if suffix.is_empty() {
        if suffix.is_empty_local() {
            // Java throws for a context without the empty context; it never comes up.
            return Pc::empty_local();
        }
        return context.clone();
    }
    let key = Rc::as_ptr(&context.0);
    if let Some(r) = visited.get(&key) {
        return r.clone();
    }
    let result = if context.is_empty() {
        suffix.clone()
    } else {
        let mut count = context.size();
        if context.has_empty() {
            count -= 1;
        }
        let rets: Vec<i32> = (0..count).map(|i| context.return_state(i)).collect();
        let parents: Vec<Pc> = (0..count)
            .map(|i| append_array(&context.parent(i), suffix, visited))
            .collect();
        let mut result = if parents.len() == 1 {
            Pc::singleton(parents[0].clone(), rets[0])
        } else {
            Pc::array(parents, rets)
        };
        if context.has_empty() {
            result = Pc::join(&result, suffix);
        }
        result
    };
    visited.insert(key, result.clone());
    result
}
