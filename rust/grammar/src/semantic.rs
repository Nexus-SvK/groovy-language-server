//! The fork's `SemanticContext`: predicates, precedence predicates and their AND/OR. Java keeps
//! AND/OR operands in `HashSet` order; here they are sorted, which gives the same equality and
//! the same results (Groovy's predicates have no side effects).

use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sem {
    None,
    Pred {
        rule: i32,
        pred: i32,
        ctx_dependent: bool,
    },
    Prec(i32),
    And(Rc<Vec<Sem>>),
    Or(Rc<Vec<Sem>>),
}

fn operands(a: &Sem, b: &Sem, and: bool) -> Vec<Sem> {
    let mut ops: Vec<Sem> = Vec::new();
    for x in [a, b] {
        match (x, and) {
            (Sem::And(v), true) | (Sem::Or(v), false) => ops.extend(v.iter().cloned()),
            _ => ops.push(x.clone()),
        }
    }
    ops.sort();
    ops.dedup();
    let precs: Vec<i32> = ops
        .iter()
        .filter_map(|o| if let Sem::Prec(p) = o { Some(*p) } else { None })
        .collect();
    ops.retain(|o| !matches!(o, Sem::Prec(_)));
    let reduced = if and {
        precs.iter().min()
    } else {
        precs.iter().max()
    };
    if let Some(p) = reduced {
        ops.push(Sem::Prec(*p));
        ops.sort();
    }
    ops
}

impl Sem {
    /// `SemanticContext.and` (null treated as NONE).
    pub fn and(a: &Sem, b: &Sem) -> Sem {
        if *a == Sem::None {
            return b.clone();
        }
        if *b == Sem::None {
            return a.clone();
        }
        let ops = operands(a, b, true);
        if ops.len() == 1 {
            return ops[0].clone();
        }
        Sem::And(Rc::new(ops))
    }

    /// `SemanticContext.or` with `None` for Java's null.
    pub fn or(a: Option<&Sem>, b: &Sem) -> Sem {
        let Some(a) = a else {
            return b.clone();
        };
        if *a == Sem::None || *b == Sem::None {
            return Sem::None;
        }
        let ops = operands(a, b, false);
        if ops.len() == 1 {
            return ops[0].clone();
        }
        Sem::Or(Rc::new(ops))
    }

    /// `eval`, with the callbacks for predicates and precedence predicates.
    pub fn eval<E>(
        &self,
        pred: &mut dyn FnMut(i32, i32, bool) -> Result<bool, E>,
        prec: &dyn Fn(i32) -> bool,
    ) -> Result<bool, E> {
        Ok(match self {
            Sem::None => pred(-1, -1, false)?,
            Sem::Pred {
                rule,
                pred: p,
                ctx_dependent,
            } => pred(*rule, *p, *ctx_dependent)?,
            Sem::Prec(p) => prec(*p),
            Sem::And(ops) => {
                for o in ops.iter() {
                    if !o.eval(pred, prec)? {
                        return Ok(false);
                    }
                }
                true
            }
            Sem::Or(ops) => {
                for o in ops.iter() {
                    if o.eval(pred, prec)? {
                        return Ok(true);
                    }
                }
                false
            }
        })
    }

    /// `evalPrecedence`: `None` for Java's null.
    pub fn eval_precedence(&self, prec: &dyn Fn(i32) -> bool) -> Option<Sem> {
        match self {
            Sem::Prec(p) => prec(*p).then_some(Sem::None),
            Sem::And(ops) => {
                let mut differs = false;
                let mut out = Vec::new();
                for o in ops.iter() {
                    let e = o.eval_precedence(prec);
                    differs |= e.as_ref() != Some(o);
                    match e {
                        None => return None,
                        Some(Sem::None) => {}
                        Some(e) => out.push(e),
                    }
                }
                if !differs {
                    return Some(self.clone());
                }
                let mut it = out.into_iter();
                let Some(first) = it.next() else {
                    return Some(Sem::None);
                };
                Some(it.fold(first, |acc, e| Sem::and(&acc, &e)))
            }
            Sem::Or(ops) => {
                let mut differs = false;
                let mut out = Vec::new();
                for o in ops.iter() {
                    let e = o.eval_precedence(prec);
                    differs |= e.as_ref() != Some(o);
                    match e {
                        Some(Sem::None) => return Some(Sem::None),
                        Some(e) => out.push(e),
                        None => {}
                    }
                }
                if !differs {
                    return Some(self.clone());
                }
                let mut it = out.into_iter();
                let first = it.next()?;
                Some(it.fold(first, |acc, e| Sem::or(Some(&acc), &e)))
            }
            _ => Some(self.clone()),
        }
    }
}
