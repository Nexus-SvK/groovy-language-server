//! The fork's parser `ATNConfig` and `ATNConfigSet`: configs merge when state, alternative and
//! semantic context are equal, joining their prediction contexts; the set keeps insertion order
//! and tracks its unique alternative, semantic contexts, outer-context dips and conflict.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::pcontext::Pc;
use crate::semantic::Sem;

#[derive(Debug, Clone)]
pub struct Config {
    pub state: usize,
    pub alt: u32,
    pub ctx: Pc,
    pub sem: Sem,
    /// Outer context depth (0..=127).
    pub depth: u8,
    pub suppress: bool,
}

impl PartialEq for Config {
    fn eq(&self, o: &Config) -> bool {
        self.state == o.state
            && self.alt == o.alt
            && self.reaches() == o.reaches()
            && self.ctx == o.ctx
            && self.sem == o.sem
            && self.suppress == o.suppress
    }
}

impl Eq for Config {}

impl Hash for Config {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.state.hash(h);
        self.alt.hash(h);
        self.reaches().hash(h);
        self.ctx.hash(h);
        self.sem.hash(h);
        self.suppress.hash(h);
    }
}

impl Config {
    pub fn create(state: usize, alt: u32, ctx: Pc, sem: Sem) -> Config {
        Config {
            state,
            alt,
            ctx,
            sem,
            depth: 0,
            suppress: false,
        }
    }

    pub fn reaches(&self) -> bool {
        self.depth != 0
    }

    pub fn set_depth(&mut self, depth: i32) {
        self.depth = depth.clamp(0, 0x7F) as u8;
    }

    pub fn to(&self, state: usize) -> Config {
        Config {
            state,
            ..self.clone()
        }
    }

    pub fn to_ctx(&self, state: usize, ctx: Pc) -> Config {
        Config {
            state,
            ctx,
            ..self.clone()
        }
    }

    pub fn to_sem(&self, state: usize, sem: Sem) -> Config {
        Config {
            state,
            sem,
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The conflicting alternatives, ascending.
    pub alts: Vec<u32>,
    pub exact: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigSet {
    pub configs: Vec<Config>,
    merged: HashMap<u64, usize>,
    unmerged: Vec<usize>,
    pub unique_alt: u32,
    pub has_semantic: bool,
    pub dips: bool,
    pub outermost: bool,
    pub conflict: Option<Conflict>,
}

fn key(c: &Config) -> u64 {
    ((c.state as u64) << 12) | u64::from(c.alt & 0xFFF)
}

impl ConfigSet {
    pub fn new() -> Self {
        ConfigSet::default()
    }

    pub fn len(&self) -> usize {
        self.configs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.configs.is_empty()
    }

    fn can_merge(left: &Config, right: &Config) -> bool {
        left.state == right.state && key(left) == key(right) && left.sem == right.sem
    }

    fn merge_into(&mut self, idx: usize, e: &Config) {
        let m = &mut self.configs[idx];
        m.depth = m.depth.max(e.depth);
        if e.suppress {
            m.suppress = true;
        }
        let joined = Pc::join(&m.ctx, &e.ctx);
        m.ctx = joined;
        self.dips |= e.reaches();
    }

    /// `ATNConfigSet.add`.
    pub fn add(&mut self, e: Config) {
        let k = key(&e);
        let merged = self.merged.get(&k).copied();
        let add_key = merged.is_none();
        if let Some(mi) = merged
            && Self::can_merge(&e, &self.configs[mi])
        {
            self.merge_into(mi, &e);
            return;
        }
        for ui in 0..self.unmerged.len() {
            let idx = self.unmerged[ui];
            if Self::can_merge(&e, &self.configs[idx]) {
                self.merge_into(idx, &e);
                if add_key {
                    self.merged.insert(k, idx);
                    self.unmerged.remove(ui);
                }
                return;
            }
        }
        let idx = self.configs.len();
        if self.configs.is_empty() {
            self.unique_alt = e.alt;
        } else if self.unique_alt != e.alt {
            self.unique_alt = 0;
        }
        self.has_semantic |= e.sem != Sem::None;
        self.dips |= e.reaches();
        self.configs.push(e);
        if add_key {
            self.merged.insert(k, idx);
        } else {
            self.unmerged.push(idx);
        }
    }

    pub fn clear(&mut self) {
        self.configs.clear();
        self.merged.clear();
        self.unmerged.clear();
        self.dips = false;
        self.has_semantic = false;
        self.unique_alt = 0;
        self.conflict = None;
    }

    pub fn is_exact_conflict(&self) -> bool {
        self.conflict.as_ref().is_some_and(|c| c.exact)
    }

    pub fn conflicting_alts(&self) -> Option<&[u32]> {
        self.conflict.as_ref().map(|c| c.alts.as_slice())
    }
}
