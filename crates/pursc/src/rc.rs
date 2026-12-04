//! Perceus-style reference counting over the Native IR.
//!
//! - Precise: a value is dropped right after its last use, not at scope end.
//! - Borrowed fields: a field loaded from a matched cell is borrowed from its parent,
//!   so pattern tests and failed alternatives cost no refcount traffic.
//! - Drop specialization: when a parent dies, a unique parent hands its live fields
//!   over without touching their counts; only a shared parent pays.
//! - Reuse: a dying unique cell becomes the memory of the next same-sized allocation.
use crate::foreign;
use crate::lower::*;
use crate::repr::Repr;
use std::collections::{BTreeSet, HashMap, HashSet};

type S = BTreeSet<V>;
type Wrap = Box<dyn FnOnce(T) -> T>;

#[derive(Clone, Default)]
struct Ctx {
    cells: HashMap<V, (u16, u16)>,     // var -> (tag, field count), inside a successful IsCtor
    fields: HashMap<V, Vec<(V, u16)>>, // parent -> borrowed (field var, index)
    parent: HashMap<V, V>,             // borrowed field var -> parent
}

impl Ctx {
    fn own(&mut self, f: V) {
        if let Some(p) = self.parent.remove(&f) {
            if let Some(fs) = self.fields.get_mut(&p) { fs.retain(|(x, _)| *x != f) }
        }
    }

    /// `live` plus every parent a live borrowed var depends on.
    fn needed(&self, live: &S) -> S {
        let mut s = live.clone();
        for v in live {
            let mut v = *v;
            while let Some(p) = self.parent.get(&v) { s.insert(*p); v = *p; }
        }
        s
    }
}

pub struct Rc { joins: HashMap<Jn, S>, lets: HashMap<V, S>, pub scalar: HashSet<V>, pub raw: HashSet<V>, pub ret_raw: Vec<bool>, pub tokens: HashSet<V>, nv: V, fields: HashSet<(u16, u16, u16)>, sig: Vec<Vec<bool>> }

impl Rc {
    pub fn new(nvars: V, repr: Repr, funcs: &[Func]) -> Self {
        let sig = funcs.iter().map(|f| f.params.iter().enumerate().map(|(k, _)| f.closure && k > 0).collect()).collect();
        let mut rc = Rc { joins: HashMap::new(), lets: HashMap::new(), scalar: repr.vars, raw: repr.raw, ret_raw: repr.ret_raw, tokens: HashSet::new(), nv: nvars, fields: repr.fields, sig };
        rc.signatures(funcs);
        rc
    }

    /// Borrow inference. A parameter is owned when the body consumes it (passes it to an owned parameter,
    /// stores it, returns it, or matches it, since a matched cell is reused), or when a tail call passes
    /// to it, because a frame that is gone cannot release a borrowed argument. Everything else is borrowed:
    /// callers keep their reference and release it after the call. Owned sets only grow, so this terminates.
    fn signatures(&mut self, funcs: &[Func]) {
        for f in funcs { self.tails(&f.body) }
        loop {
            let mut consumed = S::new();
            for f in funcs { self.consumed(&f.body, &mut consumed) }
            let mut changed = false;
            for (i, f) in funcs.iter().enumerate().filter(|(_, f)| !f.closure) {
                for (k, p) in f.params.iter().enumerate() {
                    if !self.sig[i][k] && consumed.contains(p) { self.sig[i][k] = true; changed = true }
                }
            }
            if !changed { return }
        }
    }

    fn tails(&mut self, t: &T) {
        match t {
            T::Let(_, Rhs::Block(b), k) => { self.tails(b); self.tails(k) }
            T::Let(_, _, k) => self.tails(k),
            T::Tail(Rhs::Call(g, a)) => self.sig[*g] = vec![true; a.len()],
            T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
            T::If(_, a, b) | T::IsCtor(_, _, _, a, b) | T::Join(_, a, b) => { self.tails(a); self.tails(b) }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => self.tails(b),
        }
    }

    fn consumed(&mut self, t: &T, out: &mut S) {
        match t {
            T::Let(_, r, b) => { self.consumed_rhs(r, out); self.consumed(b, out) }
            T::Tail(r) => self.consumed_rhs(r, out),
            T::Ret(x) => { out.insert(*x); }
            T::IsCtor(x, _, nf, a, b) => {
                if *nf > 0 { out.insert(*x); }
                self.consumed(a, out);
                self.consumed(b, out);
            }
            T::Cell(x, _, nf, b) => {
                if *nf > 0 { out.insert(*x); }
                self.consumed(b, out);
            }
            T::If(_, a, b) | T::Join(_, a, b) => { self.consumed(a, out); self.consumed(b, out) }
            T::Dup(..) | T::Drop(..) | T::Jump(_) | T::Fail => {}
        }
    }

    fn consumed_rhs(&mut self, r: &Rhs, out: &mut S) {
        match r {
            Rhs::Block(t) => self.consumed(t, out),
            r => out.extend(self.uses(r).0),
        }
    }

    /// Scalar fields of a constructor, as bits: their words are immediates, so releasing them needs no test.
    fn mask(&self, tag: u16, nf: u16) -> u64 {
        (0..nf.min(64)).filter(|&i| self.fields.contains(&(tag, nf, i))).fold(0, |m, i| m | 1 << i)
    }

    pub fn func(&mut self, i: usize, f: Func) -> Func {
        self.lets.clear();
        let owned = f.params.iter().copied().zip(&self.sig[i]).filter(|(_, o)| **o).map(|(p, _)| p).collect();
        Func { body: self.rc(f.body, owned, Ctx::default()), ..f }
    }

    fn fresh(&mut self) -> V { self.nv += 1; self.nv }

    /// Free variables of `t`. A `Let` is memoized by its variable, since each variable is bound once per function,
    /// so the suffix of a let chain is never walked twice.
    fn fv(&mut self, t: &T) -> S {
        match t {
            T::Let(v, r, b) => {
                if let Some(s) = self.lets.get(v) { return s.clone() }
                let mut s = self.fv(b);
                s.remove(v);
                s.extend(self.fv_rhs(r));
                self.lets.insert(*v, s.clone());
                s
            }
            T::Dup(v, b) | T::Drop(v, b) => { let mut s = self.fv(b); s.insert(*v); s }
            T::Cell(_, _, _, b) => self.fv(b),
            T::Ret(v) => S::from([*v]),
            T::Tail(r) => self.fv_rhs(r),
            T::If(v, a, b) | T::IsCtor(v, _, _, a, b) => { let mut s = self.fv(a); s.extend(self.fv(b)); s.insert(*v); s }
            T::Join(j, jb, m) => { let s = self.fv(jb); self.joins.insert(*j, s); self.fv(m) }
            T::Jump(j) => self.joins[j].clone(),
            T::Fail => S::new(),
        }
    }

    fn fv_rhs(&mut self, r: &Rhs) -> S { let (c, b) = self.uses(r); c.into_iter().chain(b).collect() }

    /// (consumed, borrowed) operands. Each consumed occurrence transfers one reference.
    fn uses(&mut self, r: &Rhs) -> (Vec<V>, Vec<V>) {
        match r {
            Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) => (vec![], vec![]),
            Rhs::SetGlobal(_, v) => (vec![*v], vec![]),
            Rhs::Prim(Op::SAppend, a) => (vec![a[0]], vec![a[1]]),
            Rhs::Prim(Op::Ext(i), a) => match foreign::consumed(*i) {
                Some(k) => (vec![a[k]], a.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, x)| *x).collect()),
                None => (vec![], a.clone()),
            },
            Rhs::Prim(_, a) => (vec![], a.clone()),
            Rhs::Call(g, a) => {
                let (owned, borrowed) = a.iter().zip(&self.sig[*g]).partition::<Vec<_>, _>(|(_, o)| **o);
                (owned.into_iter().map(|(x, _)| *x).collect(), borrowed.into_iter().map(|(x, _)| *x).collect())
            }
            Rhs::Alloc(_, a) | Rhs::Clo(_, a) => (a.clone(), vec![]),
            Rhs::Apply(f, x) => (vec![*f, *x], vec![]),
            Rhs::AllocAt(t, _, a) => (std::iter::once(*t).chain(a.iter().copied()).collect(), vec![]),
            Rhs::Copy(x) => (vec![*x], vec![]),
            Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Print(x) => (vec![], vec![*x]),
            Rhs::Set(r, _, v) => (vec![*r, *v], vec![]),
            Rhs::DropSpec { x, .. } => (vec![*x], vec![]),
            Rhs::Block(t) => (self.fv(t).into_iter().collect(), vec![]),
        }
    }

    /// Dups so that every consumed occurrence carries a reference we own.
    fn dups(cons: &[V], live: &S, owned: &S) -> Vec<V> {
        let mut n: Vec<(V, usize)> = vec![];
        for c in cons {
            match n.iter_mut().find(|(v, _)| v == c) { Some(e) => e.1 += 1, None => n.push((*c, 1)) }
        }
        n.into_iter().flat_map(|(c, k)| std::iter::repeat_n(c, if owned.contains(&c) && !live.contains(&c) { k - 1 } else { k })).collect()
    }

    /// Drops `x`. Borrowed fields of `x` still needed after `live` become owned (returned).
    fn drop_var(&mut self, x: V, live: &S, ctx: &mut Ctx, tok: Option<V>, wraps: &mut Vec<Wrap>) -> Vec<V> {
        let needed = ctx.needed(live);
        let kept: Vec<(V, u16)> = ctx.fields.remove(&x).unwrap_or_default().into_iter().filter(|(f, _)| needed.contains(f)).collect();
        for (f, _) in &kept { ctx.parent.remove(f); }
        match ctx.cells.get(&x).copied() {
            Some((tag, nf)) => {
                let res = tok.unwrap_or_else(|| { let d = self.fresh(); self.scalar.insert(d); d });
                let (kept2, mask) = (kept.clone(), self.mask(tag, nf));
                wraps.push(Box::new(move |k| T::Let(res, Rhs::DropSpec { x, nf, kept: kept2, reuse: tok.is_some(), mask }, bx(k))));
            }
            None => {
                let dups: Vec<V> = kept.iter().map(|(f, _)| *f).collect();
                wraps.push(Box::new(move |k| dups.iter().rev().fold(T::Drop(x, bx(k)), |k, f| T::Dup(*f, bx(k)))));
            }
        }
        let mut owned = vec![];
        for (f, _) in kept {
            if live.contains(&f) { owned.push(f) } else { owned.extend(self.drop_var(f, live, ctx, None, wraps)) }
        }
        owned
    }

    /// Like `drop_var`, but a matched cell donates its memory to a same-sized allocation in `body`.
    fn drop_reusing(&mut self, x: V, live: &S, ctx: &mut Ctx, body: &mut T, wraps: &mut Vec<Wrap>) -> Vec<V> {
        let mut tok = None;
        if let Some(&(_, nf)) = ctx.cells.get(&x) {
            let t = self.fresh();
            if assign(body, t, nf) { self.tokens.insert(t); tok = Some(t); self.forget(body); }
        }
        let mut owned = self.drop_var(x, live, ctx, tok, wraps);
        owned.extend(tok);
        owned
    }

    /// Drops the memoized free variables of the lets in `t`, after `assign` changed what they use.
    fn forget(&mut self, t: &mut T) {
        if let T::Let(v, _, _) = t { self.lets.remove(v); }
        each_child(t, &mut |c| self.forget(c));
    }

    fn rc(&mut self, t: T, mut owned: S, mut ctx: Ctx) -> T {
        match t {
            T::Let(v, Rhs::Field(x, i, sh), body) if !self.scalar.contains(&v) => {
                ctx.parent.insert(v, x);
                ctx.fields.entry(x).or_default().push((v, i));
                let mut body = *body;
                let live = self.fv(&body);
                let mut next: S = owned.intersection(&live).copied().collect();
                let mut wraps = vec![];
                for d in owned.difference(&live).copied().collect::<Vec<_>>() {
                    next.extend(self.drop_reusing(d, &live, &mut ctx, &mut body, &mut wraps));
                }
                let out = self.rc(body, next, ctx);
                T::Let(v, Rhs::Field(x, i, sh), bx(wraps.into_iter().rev().fold(out, |k, w| w(k))))
            }
            T::Let(v, r, body) => {
                // Static data and top-level constants are immortal: a reference to one is borrowed, never dropped.
                let immortal = matches!(r, Rhs::Static(_) | Rhs::Global(_));
                let mut body = *body;
                let live = self.fv(&body);
                // A block moves in the owned variables it uses last and borrows the ones still live after it.
                // Borrowed fields are owned inside, since the block does not know their parents.
                let cons: Vec<V> = match &r {
                    Rhs::Block(t) => self.fv(t).into_iter().filter(|x| owned.contains(x) && !live.contains(x) || ctx.parent.contains_key(x)).collect(),
                    r => self.uses(r).0,
                };
                let r = match r {
                    Rhs::Block(t) => Rhs::Block(bx(self.rc(*t, cons.iter().copied().collect(), Ctx { cells: ctx.cells.clone(), ..Ctx::default() }))),
                    r => r,
                };
                let mut pre = Self::dups(&cons, &live, &owned);
                // A parent whose last reference leaves with this rhs: its needed borrowed fields must be owned first.
                let needed = ctx.needed(&live);
                let leaving: Vec<V> = cons.iter().filter(|c| owned.contains(c) && !live.contains(c)).copied().collect();
                for c in &leaving {
                    for (f, _) in ctx.fields.remove(c).unwrap_or_default() {
                        ctx.parent.remove(&f);
                        if needed.contains(&f) { pre.push(f); owned.insert(f); }
                    }
                }
                let mut next: S = owned.intersection(&live).copied().collect();
                let mut wraps = vec![];
                for d in owned.iter().filter(|o| !live.contains(o) && !cons.contains(o)).copied().collect::<Vec<_>>() {
                    next.extend(self.drop_reusing(d, &live, &mut ctx, &mut body, &mut wraps));
                }
                if !immortal {
                    if live.contains(&v) { next.insert(v); } else if !self.scalar.contains(&v) { wraps.push(Box::new(move |k| T::Drop(v, bx(k)))); }
                }
                let out = wraps.into_iter().rev().fold(self.rc(body, next, ctx), |k, w| w(k));
                pre.into_iter().fold(T::Let(v, r, bx(out)), |k, d| T::Dup(d, bx(k)))
            }
            T::Ret(x) => {
                let live = S::from([x]);
                let mut wraps = vec![];
                for d in owned.iter().filter(|d| **d != x).copied().collect::<Vec<_>>() { self.drop_var(d, &live, &mut ctx, None, &mut wraps); }
                let out = wraps.into_iter().rev().fold(T::Ret(x), |k, w| w(k));
                if owned.contains(&x) { out } else { T::Dup(x, bx(out)) }
            }
            T::Tail(mut r) => {
                let (cons, bor) = self.uses(&r);
                debug_assert!(bor.is_empty(), "tail rhs must not borrow operands");
                let live: S = cons.iter().copied().collect();
                let reuse = match &r {
                    Rhs::Alloc(_, a) => owned.iter().copied().find(|d| !live.contains(d) && ctx.cells.get(d).map(|c| c.1) == Some(a.len() as u16)),
                    _ => None,
                };
                let mut wraps = vec![];
                let mut now_owned = owned.clone();
                for d in owned.iter().filter(|d| !live.contains(d)).copied().collect::<Vec<_>>() {
                    let tok = (Some(d) == reuse).then(|| { let t = self.fresh(); self.tokens.insert(t); t });
                    if let (Some(t), Rhs::Alloc(tag, a)) = (tok, &mut r) { r = Rhs::AllocAt(t, *tag, std::mem::take(a)); }
                    now_owned.extend(self.drop_var(d, &live, &mut ctx, tok, &mut wraps));
                }
                let pre = Self::dups(&cons, &S::new(), &now_owned);
                let out = wraps.into_iter().rev().fold(T::Tail(r), |k, w| w(k));
                pre.into_iter().fold(out, |k, d| T::Dup(d, bx(k)))
            }
            T::If(c, a, b) => T::If(c, bx(self.branch(*a, &owned, ctx.clone())), bx(self.branch(*b, &owned, ctx))),
            T::IsCtor(x, tag, nf, a, b) => {
                let mut inner = ctx.clone();
                if nf > 0 { inner.cells.insert(x, (tag, nf)); }
                T::IsCtor(x, tag, nf, bx(self.branch(*a, &owned, inner)), bx(self.branch(*b, &owned, ctx)))
            }
            T::Cell(x, tag, nf, body) => {
                let mut body = *body;
                if nf > 0 { ctx.cells.insert(x, (tag, nf)); }
                let live = self.fv(&body);
                let mut next: S = owned.intersection(&live).copied().collect();
                let mut wraps = vec![];
                for d in owned.difference(&live).copied().collect::<Vec<_>>() {
                    next.extend(self.drop_reusing(d, &live, &mut ctx, &mut body, &mut wraps));
                }
                let out = self.rc(body, next, ctx);
                T::Cell(x, tag, nf, bx(wraps.into_iter().rev().fold(out, |k, w| w(k))))
            }
            T::Join(j, jb, m) => {
                let lj = self.fv(&jb);
                self.joins.insert(j, lj.clone());
                // Borrowed vars the join body needs become owned before the join point.
                let promote: Vec<V> = lj.iter().filter(|f| ctx.parent.contains_key(f)).copied().collect();
                for f in &promote { ctx.own(*f); owned.insert(*f); }
                let jb = self.rc(*jb, lj.intersection(&owned).copied().collect(), ctx.clone());
                let out = T::Join(j, bx(jb), bx(self.rc(*m, owned, ctx)));
                promote.into_iter().fold(out, |k, f| T::Dup(f, bx(k)))
            }
            T::Jump(j) => {
                let lj = self.joins[&j].clone();
                let mut wraps = vec![];
                for d in owned.difference(&lj).copied().collect::<Vec<_>>() { self.drop_var(d, &lj, &mut ctx, None, &mut wraps); }
                wraps.into_iter().rev().fold(T::Jump(j), |k, w| w(k))
            }
            T::Fail => T::Fail,
            T::Dup(..) | T::Drop(..) => unreachable!("rc runs once"),
        }
    }

    fn branch(&mut self, t: T, owned: &S, mut ctx: Ctx) -> T {
        let live = self.fv(&t);
        let mut keep: S = owned.intersection(&live).copied().collect();
        let mut wraps = vec![];
        for d in owned.difference(&live).copied().collect::<Vec<_>>() {
            keep.extend(self.drop_var(d, &live, &mut ctx, None, &mut wraps));
        }
        let out = self.rc(t, keep, ctx);
        wraps.into_iter().rev().fold(out, |k, w| w(k))
    }
}

/// Hands a reuse token to the first same-sized allocation on every path through `t`.
fn assign(t: &mut T, tok: V, nf: u16) -> bool {
    match t {
        T::Let(_, r, b) => match assign_rhs(r, tok, nf) { Some(true) => true, _ => assign(b, tok, nf) },
        T::Tail(r) => assign_rhs(r, tok, nf) == Some(true),
        T::If(_, a, b) | T::IsCtor(_, _, _, a, b) => { let x = assign(a, tok, nf); assign(b, tok, nf) || x }
        T::Cell(_, _, _, b) => assign(b, tok, nf),
        T::Join(_, _, m) => assign(m, tok, nf),
        _ => false,
    }
}

fn assign_rhs(r: &mut Rhs, tok: V, nf: u16) -> Option<bool> {
    match r {
        Rhs::Alloc(tag, a) if a.len() == nf as usize => { *r = Rhs::AllocAt(tok, *tag, std::mem::take(a)); Some(true) }
        Rhs::Block(t) => Some(assign(t, tok, nf)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corefn::{Ex, Lit, Module};
    use crate::repr;

    fn collect_defs(t: &T, defs: &mut Vec<V>) {
        match t {
            T::Let(v, r, b) => {
                defs.push(*v);
                if let Rhs::Block(bt) = r { collect_defs(bt, defs); }
                collect_defs(b, defs);
            }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_defs(b, defs),
            T::Tail(Rhs::Block(bt)) => collect_defs(bt, defs),
            T::If(_, a, b) | T::IsCtor(_, _, _, a, b) | T::Join(_, a, b) => { collect_defs(a, defs); collect_defs(b, defs); }
            T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
        }
    }

    fn set_results_are_dropped(t: &T) -> bool {
        match t {
            T::Let(lhs, Rhs::Set(..), b) => matches!(&**b, T::Drop(d, _) if d == lhs) && set_results_are_dropped(b),
            T::Let(_, r, b) => (match r { Rhs::Block(bt) => set_results_are_dropped(bt), _ => true }) && set_results_are_dropped(b),
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => set_results_are_dropped(b),
            T::Tail(Rhs::Block(bt)) => set_results_are_dropped(bt),
            T::If(_, a, b) | T::IsCtor(_, _, _, a, b) | T::Join(_, a, b) => set_results_are_dropped(a) && set_results_are_dropped(b),
            T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => true,
        }
    }

    #[test]
    fn rec_value_ssa_and_rc() {
        let main_expr = Ex::Let(
            vec![(
                "go".into(),
                Ex::App(
                    Box::new(Ex::Global("Main.Pair".into())),
                    Box::new(Ex::Abs("_".into(), Box::new(Ex::Var("go".into())))),
                ),
                true,
            )],
            Box::new(Ex::Var("go".into())),
        );
        let mods = vec![Module {
            name: "Main".into(),
            decls: vec![
                ("Pair".into(), Ex::Ctor("Pair".into(), "Pair".into(), 2)),
                ("main".into(), main_expr),
            ],
            foreign: vec![],
        }];
        let prog = lower(&mods, false).expect("lower");
        let repr = repr::analyze(&prog);
        let mut rc = Rc::new(prog.nvars, repr, &prog.funcs);
        let funcs: Vec<Func> = prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect();
        for f in &funcs {
            let mut defs = vec![];
            collect_defs(&f.body, &mut defs);
            let uniq: HashSet<V> = defs.iter().copied().collect();
            assert_eq!(defs.len(), uniq.len(), "duplicate variable binding in {}", f.name);
            assert!(set_results_are_dropped(&f.body), "Set result not dropped in {}", f.name);
        }
    }

    #[test]
    fn mixed_rec_group_lowers() {
        // let rec f = \x -> g x; v = Pair v 1; g = \x -> v in f 0
        let main_expr = Ex::Let(
            vec![
                ("f".into(), Ex::Abs("x".into(), Box::new(Ex::App(Box::new(Ex::Var("g".into())), Box::new(Ex::Var("x".into()))))), true),
                ("v".into(), Ex::App(Box::new(Ex::App(Box::new(Ex::Global("Main.Pair".into())), Box::new(Ex::Var("v".into())))), Box::new(Ex::Lit(Lit::Int(1)))), true),
                ("g".into(), Ex::Abs("x".into(), Box::new(Ex::Var("v".into()))), true),
            ],
            Box::new(Ex::App(Box::new(Ex::Var("f".into())), Box::new(Ex::Lit(Lit::Int(0))))),
        );
        let mods = vec![Module {
            name: "Main".into(),
            decls: vec![
                ("Pair".into(), Ex::Ctor("Pair".into(), "Pair".into(), 2)),
                ("main".into(), main_expr),
            ],
            foreign: vec![],
        }];
        let prog = lower(&mods, false).expect("mixed rec group should lower");
        assert!(!prog.funcs.is_empty());
    }
}
