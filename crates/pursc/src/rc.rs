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

/// A reference a frame owns across a call that can unwind: a value to release, or a reuse token (0 or a dead cell).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Owned { Ref(V), Token(V) }

pub struct Rc {
    joins: HashMap<Jn, S>,
    lets: HashMap<V, S>,
    pub scalar: HashSet<V>,
    pub raw: HashSet<V>,
    pub ret_raw: Vec<bool>,
    pub num_raw: HashSet<V>,
    pub ret_num: Vec<bool>,
    pub num_statics: HashMap<usize, i64>,
    pub rec_scalar: HashSet<i64>,
    pub rec_shapes: Vec<Vec<i64>>,
    pub rec_shape: HashMap<V, usize>,
    pub ref_scalar: HashSet<V>,
    pub tokens: HashSet<V>,
    pub tok_nf: HashMap<V, u16>,
    /// Reuse token -> `(original_cell_var, original_tag)`.
    pub tok_origin: HashMap<V, (V, u16)>,
    /// Variable bound by `Rhs::Field(cell, slot, _)` -> `(cell, slot)`.
    pub field_src: HashMap<V, (V, u16)>,
    nv: V,
    fields: HashSet<(u16, u16, u16)>,
    sig: Vec<Vec<bool>>,
    pub can_throw: Vec<bool>,
    /// Per function, the owned references at each call site that can unwind, by the variable the call binds.
    pub cleanups: Vec<HashMap<V, Vec<Owned>>>,
    cur: usize,
}

impl Rc {
    pub fn new(nvars: V, repr: Repr, funcs: &[Func]) -> Self {
        let sig = funcs.iter().map(|f| f.params.iter().enumerate().map(|(k, _)| f.closure && k > 0).collect()).collect();
        let can_throw = compute_can_throw(funcs);
        let mut rc = Rc {
            joins: HashMap::new(),
            lets: HashMap::new(),
            scalar: repr.vars,
            raw: repr.raw,
            ret_raw: repr.ret_raw,
            num_raw: repr.num_raw,
            ret_num: repr.ret_num,
            num_statics: repr.num_statics,
            rec_scalar: repr.rec_scalar,
            rec_shapes: repr.rec_shapes,
            rec_shape: repr.rec_shape,
            ref_scalar: repr.ref_scalar,
            tokens: HashSet::new(),
            tok_nf: HashMap::new(),
            tok_origin: HashMap::new(),
            field_src: HashMap::new(),
            nv: nvars,
            fields: repr.fields,
            sig,
            can_throw,
            cleanups: vec![HashMap::new(); funcs.len()],
            cur: 0,
        };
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
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { self.tails(a); self.tails(b) }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => self.tails(b),
        }
    }

    fn consumed(&mut self, t: &T, out: &mut S) {
        match t {
            T::Let(_, r, b) => { self.consumed_rhs(r, out); self.consumed(b, out) }
            T::Tail(r) => self.consumed_rhs(r, out),
            T::Ret(x) => { out.insert(*x); }
            T::IsCtor(x, _, nf, _, a, b) => {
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
        collect_field_src(&f.body, &mut self.field_src);
        let owned: S = f.params.iter().copied().zip(&self.sig[i]).filter(|(_, o)| **o).map(|(p, _)| p).collect();
        let entry: Vec<Owned> = owned.iter().filter(|v| self.own(**v)).map(|v| Owned::Ref(*v)).collect();
        let body = self.rc(f.body, owned, Ctx::default());
        Func { body: self.cleanup(i, entry, body), ..f }
    }

    /// Whether a variable holds a heap reference (not an immediate, a raw Int, or a scalar).
    fn own(&self, v: V) -> bool { !self.scalar.contains(&v) && !self.raw.contains(&v) }

    /// The owned references at each call that can unwind, and each `Fail` with the references its frame owns: the
    /// landing pads release those as the exception unwinds. Forward over the final IR, from the references the
    /// function owns on entry. Tokens are tracked too, so a dead cell kept for reuse is freed.
    fn cleanup(&mut self, i: usize, entry: Vec<Owned>, body: T) -> T {
        self.lets.clear();
        let (mut map, mut joins) = (HashMap::new(), HashMap::new());
        self.cur = i;
        let body = self.cl(body, entry, &mut map, &mut joins);
        self.cleanups[i] = map;
        body
    }

    fn cl(&mut self, t: T, mut o: Vec<Owned>, map: &mut HashMap<V, Vec<Owned>>, joins: &mut HashMap<Jn, Vec<Owned>>) -> T {
        match t {
            T::Let(x, r, body) => {
                let (cons, _) = self.uses(&r);
                let entry = consume(&mut o, &cons);
                let r = match r {
                    Rhs::Block(inner) => Rhs::Block(Box::new(self.cl(*inner, entry, map, joins))),
                    r => {
                        if self.may_unwind(&r) { map.insert(x, sorted(o.clone())); }
                        r
                    }
                };
                match &r {
                    Rhs::DropSpec { kept, reuse, .. } => {
                        o.extend(kept.iter().filter(|(v, _)| self.own(*v)).map(|(v, _)| Owned::Ref(*v)));
                        if *reuse { o.push(Owned::Token(x)) }
                    }
                    r if owned_result(r) && self.own(x) => o.push(Owned::Ref(x)),
                    _ => {}
                }
                T::Let(x, r, Box::new(self.cl(*body, o, map, joins)))
            }
            T::Dup(x, b) => {
                if self.own(x) { o.push(Owned::Ref(x)) }
                T::Dup(x, Box::new(self.cl(*b, o, map, joins)))
            }
            T::Drop(x, b) => {
                take(&mut o, x);
                T::Drop(x, Box::new(self.cl(*b, o, map, joins)))
            }
            T::Tail(r) => {
                let (cons, _) = self.uses(&r);
                let entry = consume(&mut o, &cons);
                match r {
                    Rhs::Block(inner) => T::Tail(Rhs::Block(Box::new(self.cl(*inner, entry, map, joins)))),
                    r if self.may_unwind(&r) && !o.is_empty() && !matches!(r, Rhs::Call(g, _) if g == self.cur) => {
                        let x = self.fresh();
                        map.insert(x, sorted(o));
                        T::Let(x, r, Box::new(T::Ret(x)))
                    }
                    r => {
                        debug_assert!(o.is_empty() || matches!(r, Rhs::Call(g, _) if g == self.cur) || !self.may_unwind(&r), "owned references across a self tail call");
                        T::Tail(r)
                    }
                }
            }
            T::If(c, a, b) => T::If(c, Box::new(self.cl(*a, o.clone(), map, joins)), Box::new(self.cl(*b, o, map, joins))),
            T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(x, tag, nf, sole, Box::new(self.cl(*a, o.clone(), map, joins)), Box::new(self.cl(*b, o, map, joins))),
            T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, Box::new(self.cl(*b, o, map, joins))),
            T::Join(j, jb, m) => {
                let m = self.cl(*m, o.clone(), map, joins);
                let entry = joins.get(&j).cloned().unwrap_or(o);
                T::Join(j, Box::new(self.cl(*jb, entry, map, joins)), Box::new(m))
            }
            T::Jump(j) => {
                joins.insert(j, sorted(o));
                T::Jump(j)
            }
            T::Ret(v) => T::Ret(v),
            T::Fail => {
                let mut k = T::Fail;
                for it in o.into_iter().rev() {
                    k = match it {
                        Owned::Ref(v) => T::Drop(v, Box::new(k)),
                        Owned::Token(t) => { let x = self.fresh(); T::Let(x, Rhs::FreeToken(t), Box::new(k)) }
                    };
                }
                k
            }
        }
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
            T::If(v, a, b) | T::IsCtor(v, _, _, _, a, b) => { let mut s = self.fv(a); s.extend(self.fv(b)); s.insert(*v); s }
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
            Rhs::FreeToken(t) => (vec![*t], vec![]),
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
    fn drop_var(&mut self, x: V, live: &S, ctx: &mut Ctx, tok: Option<V>, mut body: Option<&mut T>, wraps: &mut Vec<Wrap>) -> Vec<V> {
        let needed = ctx.needed(live);
        let kept: Vec<(V, u16)> = ctx.fields.remove(&x).unwrap_or_default().into_iter().filter(|(f, _)| needed.contains(f)).collect();
        debug_assert!({ let mut ix: Vec<u16> = kept.iter().map(|k| k.1).collect(); ix.sort_unstable(); ix.windows(2).all(|w| w[0] != w[1]) });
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
            if live.contains(&f) {
                owned.push(f);
            } else if let Some(b) = body.as_deref_mut() {
                owned.extend(self.drop_reusing(f, live, ctx, b, wraps));
            } else {
                owned.extend(self.drop_var(f, live, ctx, None, None, wraps));
            }
        }
        owned
    }

    /// Like `drop_var`, but a matched cell donates its memory to a same-sized allocation in `body`.
    fn drop_reusing(&mut self, x: V, live: &S, ctx: &mut Ctx, body: &mut T, wraps: &mut Vec<Wrap>) -> Vec<V> {
        let mut tok = None;
        if let Some(&(orig_tag, nf)) = ctx.cells.get(&x) {
            let t = self.fresh();
            if assign(body, t, nf) {
                self.tokens.insert(t);
                self.tok_nf.insert(t, nf);
                self.tok_origin.insert(t, (x, orig_tag));
                tok = Some(t);
                self.forget(body);
            }
        }
        let mut owned = self.drop_var(x, live, ctx, tok, Some(body), wraps);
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
                for d in owned.iter().filter(|d| **d != x).copied().collect::<Vec<_>>() { self.drop_var(d, &live, &mut ctx, None, None, &mut wraps); }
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
                    let tok = (Some(d) == reuse).then(|| {
                        let t = self.fresh();
                        let (orig_tag, nf) = ctx.cells[&d];
                        self.tokens.insert(t);
                        self.tok_nf.insert(t, nf);
                        self.tok_origin.insert(t, (d, orig_tag));
                        t
                    });
                    if let (Some(t), Rhs::Alloc(tag, a)) = (tok, &mut r) { r = Rhs::AllocAt(t, *tag, std::mem::take(a)); }
                    now_owned.extend(self.drop_var(d, &live, &mut ctx, tok, None, &mut wraps));
                }
                let pre = Self::dups(&cons, &S::new(), &now_owned);
                let out = wraps.into_iter().rev().fold(T::Tail(r), |k, w| w(k));
                pre.into_iter().fold(out, |k, d| T::Dup(d, bx(k)))
            }
            T::If(c, a, b) => T::If(c, bx(self.branch(*a, &owned, ctx.clone())), bx(self.branch(*b, &owned, ctx))),
            T::IsCtor(x, tag, nf, sole, a, b) => {
                let mut inner = ctx.clone();
                if nf > 0 { inner.cells.insert(x, (tag, nf)); }
                T::IsCtor(x, tag, nf, sole, bx(self.branch(*a, &owned, inner)), bx(self.branch(*b, &owned, ctx)))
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
                for d in owned.difference(&lj).copied().collect::<Vec<_>>() { self.drop_var(d, &lj, &mut ctx, None, None, &mut wraps); }
                wraps.into_iter().rev().fold(T::Jump(j), |k, w| w(k))
            }
            T::Fail => T::Fail,
            T::Dup(..) | T::Drop(..) => unreachable!("rc runs once"),
        }
    }

    fn branch(&mut self, mut t: T, owned: &S, mut ctx: Ctx) -> T {
        let live = self.fv(&t);
        let mut keep: S = owned.intersection(&live).copied().collect();
        let mut wraps = vec![];
        for d in owned.difference(&live).copied().collect::<Vec<_>>() {
            keep.extend(self.drop_reusing(d, &live, &mut ctx, &mut t, &mut wraps));
        }
        let out = self.rc(t, keep, ctx);
        wraps.into_iter().rev().fold(out, |k, w| w(k))
    }
    /// Whether a call-site operation can unwind: it runs PureScript code (a call that can throw, an application, a
    /// callback in an array or serve op) or a foreign that may throw. Every other op is inline or a plain runtime helper.
    fn may_unwind(&self, r: &Rhs) -> bool {
        match r {
            Rhs::Call(g, _) => self.can_throw[*g],
            Rhs::Apply(..) => true,
            Rhs::Prim(op, _) => matches!(op, Op::ArrMap | Op::ArrBind | Op::ShowArr | Op::ArrEq | Op::ArrOrd | Op::Serve | Op::Ext(_) | Op::UserExt(..)),
            _ => false,
        }
    }
}

fn collect_field_src(t: &T, out: &mut HashMap<V, (V, u16)>) {
    match t {
        T::Let(v, Rhs::Field(x, slot, Some(_)), b) => {
            out.insert(*v, (*x, *slot));
            collect_field_src(b, out);
        }
        T::Let(_, Rhs::Block(bt), b) => {
            collect_field_src(bt, out);
            collect_field_src(b, out);
        }
        T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_field_src(b, out),
        T::Tail(Rhs::Block(bt)) => collect_field_src(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            collect_field_src(a, out);
            collect_field_src(b, out);
        }
        T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
    }
}

fn compute_can_throw(funcs: &[Func]) -> Vec<bool> {
    fn scan(t: &T, calls: &mut Vec<usize>) -> bool {
        match t {
            T::Fail => true,
            T::Let(_, r, b) => scan_rhs(r, calls) | scan(b, calls),
            T::Tail(r) => scan_rhs(r, calls),
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => scan(b, calls),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => scan(a, calls) | scan(b, calls),
            T::Ret(_) | T::Jump(_) => false,
        }
    }
    fn scan_rhs(r: &Rhs, calls: &mut Vec<usize>) -> bool {
        match r {
            Rhs::Call(g, _) => { calls.push(*g); false }
            Rhs::Apply(..) => true,
            Rhs::Prim(op, _) => matches!(op, Op::ArrMap | Op::ArrBind | Op::ShowArr | Op::ArrEq | Op::ArrOrd | Op::Serve | Op::Ext(_) | Op::UserExt(..)),
            Rhs::Block(b) => scan(b, calls),
            _ => false,
        }
    }
    let mut can = vec![false; funcs.len()];
    let mut calls = vec![vec![]; funcs.len()];
    for (i, f) in funcs.iter().enumerate() {
        can[i] = scan(&f.body, &mut calls[i]);
    }
    loop {
        let mut changed = false;
        for i in 0..funcs.len() {
            if !can[i] && calls[i].iter().any(|&g| can[g]) {
                can[i] = true;
                changed = true;
            }
        }
        if !changed { return can }
    }
}

/// Hands a reuse token to the first same-sized allocation on every path through `t`.
fn sorted(mut o: Vec<Owned>) -> Vec<Owned> {
    o.sort();
    o
}

/// Whether the result of `r` is a new owned reference (before the scalar and raw filter).
fn owned_result(r: &Rhs) -> bool {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Field(..) | Rhs::Static(_) | Rhs::Global(_) | Rhs::SetGlobal(..) | Rhs::Print(_) | Rhs::FreeToken(_) | Rhs::DropSpec { .. } => false,
        Rhs::Prim(op, _) => op.allocates() || op.yields_num(),
        _ => true,
    }
}

/// Removes one reference of each consumed variable and returns what was removed.
fn consume(o: &mut Vec<Owned>, cons: &[V]) -> Vec<Owned> {
    cons.iter().filter_map(|c| take(o, *c)).collect()
}

fn take(o: &mut Vec<Owned>, v: V) -> Option<Owned> {
    let at = o.iter().position(|it| *it == Owned::Ref(v)).or_else(|| o.iter().position(|it| *it == Owned::Token(v)))?;
    Some(o.remove(at))
}

fn assign(t: &mut T, tok: V, nf: u16) -> bool {
    let mut live_jumps = HashSet::new();
    assign_ex(t, tok, nf, &mut live_jumps)
}

fn assign_ex(t: &mut T, tok: V, nf: u16, live_jumps: &mut HashSet<Jn>) -> bool {
    match t {
        T::Let(_, r, b) => match assign_rhs(r, tok, nf, live_jumps) {
            Some(true) => true,
            _ => assign_ex(b, tok, nf, live_jumps),
        },
        T::Tail(r) => assign_rhs(r, tok, nf, live_jumps) == Some(true),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) => {
            let x = assign_ex(a, tok, nf, live_jumps);
            assign_ex(b, tok, nf, live_jumps) || x
        }
        T::Cell(_, _, _, b) => assign_ex(b, tok, nf, live_jumps),
        T::Jump(j) => {
            live_jumps.insert(*j);
            false
        }
        T::Join(j, jb, m) => {
            let cm = assign_ex(m, tok, nf, live_jumps);
            let cj = if live_jumps.remove(j) { assign_ex(jb, tok, nf, live_jumps) } else { false };
            cm || cj
        }
        _ => false,
    }
}

fn assign_rhs(r: &mut Rhs, tok: V, nf: u16, live_jumps: &mut HashSet<Jn>) -> Option<bool> {
    match r {
        Rhs::Alloc(tag, a) if a.len() == nf as usize => { *r = Rhs::AllocAt(tok, *tag, std::mem::take(a)); Some(true) }
        Rhs::Block(t) => Some(assign_ex(t, tok, nf, live_jumps)),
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
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { collect_defs(a, defs); collect_defs(b, defs); }
            T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
        }
    }

    fn set_results_are_dropped(t: &T) -> bool {
        match t {
            T::Let(lhs, Rhs::Set(..), b) => matches!(&**b, T::Drop(d, _) if d == lhs) && set_results_are_dropped(b),
            T::Let(_, r, b) => (match r { Rhs::Block(bt) => set_results_are_dropped(bt), _ => true }) && set_results_are_dropped(b),
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => set_results_are_dropped(b),
            T::Tail(Rhs::Block(bt)) => set_results_are_dropped(bt),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => set_results_are_dropped(a) && set_results_are_dropped(b),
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

    fn pair(a: Ex, b: Ex) -> Ex { Ex::App(Box::new(Ex::App(Box::new(Ex::Global("Main.Pair".into())), Box::new(a))), Box::new(b)) }
    fn call(f: &str, a: Ex) -> Ex { Ex::App(Box::new(Ex::Global(format!("Main.{f}"))), Box::new(a)) }
    fn var(v: &str) -> Ex { Ex::Var(v.into()) }
    fn bind(n: &str, e: Ex, body: Ex) -> Ex { Ex::Let(vec![(n.into(), e, false)], Box::new(body)) }
    fn lam(n: &str, body: Ex) -> Ex { Ex::Abs(n.into(), Box::new(body)) }

    /// Lowers `decls` as module Main and runs the reference counting pass and the cleanup pass over every function.
    fn counted(decls: Vec<(&str, Ex)>) -> (Vec<Func>, Rc) {
        let mods = vec![Module { name: "Main".into(), decls: decls.into_iter().map(|(n, e)| (n.into(), e)).collect(), foreign: vec![] }];
        let prog = lower(&mods, false).expect("lower");
        let repr = repr::analyze(&prog);
        let mut rc = Rc::new(prog.nvars, repr, &prog.funcs);
        let funcs = prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect();
        (funcs, rc)
    }

    fn lets_of(t: &T, out: &mut Vec<(V, Rhs)>) {
        match t {
            T::Let(v, r, b) => {
                out.push((*v, r.clone()));
                if let Rhs::Block(bt) = r { lets_of(bt, out); }
                lets_of(b, out);
            }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => lets_of(b, out),
            T::Tail(Rhs::Block(bt)) => lets_of(bt, out),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { lets_of(a, out); lets_of(b, out); }
            T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
        }
    }

    fn pair_var(lets: &[(V, Rhs)]) -> V { lets.iter().find(|(_, r)| matches!(r, Rhs::Alloc(..))).expect("pair").0 }

    fn call_var(lets: &[(V, Rhs)]) -> V { lets.iter().find(|(_, r)| matches!(r, Rhs::Call(..))).expect("call").0 }

    /// `h` borrows its argument and `g` consumes it. Both are recursive, so lowering keeps them as calls instead of
    /// inlining them into their callers, and each has a non-exhaustive `Case` so `can_throw` treats them as unwinding.
    fn callees() -> Vec<(&'static str, Ex)> {
        let unwind = |body| Ex::Case(
            vec![Ex::Lit(Lit::Int(0))],
            vec![crate::corefn::Alt { binders: vec![crate::corefn::Binder::Lit(Lit::Int(0))], body: crate::corefn::Body::Plain(body) }],
        );
        vec![
            ("Pair", Ex::Ctor("Pair".into(), "Pair".into(), 2)),
            ("h", lam("n", bind("r", call("h", var("n")), unwind(pair(var("r"), var("r")))))),
            ("g", lam("a", bind("r", call("g", var("a")), unwind(pair(var("r"), var("a")))))),
        ]
    }

    fn with_main(mut decls: Vec<(&'static str, Ex)>, main: Ex) -> Vec<(&'static str, Ex)> {
        decls.push(("main", main));
        decls
    }

    fn main_lets(funcs: &[Func]) -> (usize, Vec<(V, Rhs)>) {
        let main = funcs.iter().position(|f| f.name.ends_with("_main")).expect("main");
        let mut lets = vec![];
        lets_of(&funcs[main].body, &mut lets);
        (main, lets)
    }

    #[test]
    fn call_records_owned_allocation_used_after() {
        // main = \u -> let p = Pair 1 2 in let r = h 0 in Pair r p
        let main = lam("u", bind("p", pair(Ex::Lit(Lit::Int(1)), Ex::Lit(Lit::Int(2))), bind("r", call("h", Ex::Lit(Lit::Int(0))), pair(var("r"), var("p")))));
        let (funcs, rc) = counted(with_main(callees(), main));
        let (m, lets) = main_lets(&funcs);
        let (p, r) = (pair_var(&lets), call_var(&lets));
        assert_eq!(rc.cleanups[m].get(&r), Some(&vec![Owned::Ref(p)]));
    }

    #[test]
    fn borrowed_parameter_never_appears() {
        // f = \x -> let r = h 0 in let s = h x in case 0 of 0 -> Pair r s; _ -> f x, where h borrows its argument.
        let body = bind("r", call("h", Ex::Lit(Lit::Int(0))), bind("s", call("h", var("x")), pair(var("r"), var("s"))));
        let f = lam("x", Ex::Case(vec![Ex::Lit(Lit::Int(0))], vec![
            crate::corefn::Alt { binders: vec![crate::corefn::Binder::Lit(Lit::Int(0))], body: crate::corefn::Body::Plain(body) },
            crate::corefn::Alt { binders: vec![crate::corefn::Binder::Null], body: crate::corefn::Body::Plain(call("f", var("x"))) },
        ]));
        let mut decls = callees();
        decls.push(("f", f));
        let (funcs, rc) = counted(with_main(decls, lam("u", call("f", Ex::Lit(Lit::Int(0))))));
        let f = funcs.iter().position(|f| f.name.ends_with("_f")).expect("f");
        let mut lets = vec![];
        lets_of(&funcs[f].body, &mut lets);
        let r = call_var(&lets);
        assert_eq!(rc.cleanups[f].get(&r).map(Vec::as_slice).unwrap_or_default(), &[] as &[Owned]);
    }

    #[test]
    fn consumed_argument_does_not_appear() {
        // main = \u -> let p = Pair 1 2 in let r = g p in r, where g consumes its argument.
        let main = lam("u", bind("p", pair(Ex::Lit(Lit::Int(1)), Ex::Lit(Lit::Int(2))), bind("r", call("g", var("p")), var("r"))));
        let (funcs, rc) = counted(with_main(callees(), main));
        let (m, lets) = main_lets(&funcs);
        let r = call_var(&lets);
        assert_eq!(rc.cleanups[m].get(&r).map(Vec::as_slice).unwrap_or_default(), &[] as &[Owned]);
    }

    #[test]
    fn consumed_then_used_is_held_once_across_call() {
        // main = \u -> let p = Pair 1 2 in let r = g p in Pair r p: g consumes one reference, the frame keeps the other.
        let main = lam("u", bind("p", pair(Ex::Lit(Lit::Int(1)), Ex::Lit(Lit::Int(2))), bind("r", call("g", var("p")), pair(var("r"), var("p")))));
        let (funcs, rc) = counted(with_main(callees(), main));
        let (m, lets) = main_lets(&funcs);
        let (p, r) = (pair_var(&lets), call_var(&lets));
        assert_eq!(rc.cleanups[m].get(&r), Some(&vec![Owned::Ref(p)]));
    }

    #[test]
    fn pure_recursive_call_needs_no_cleanup() {
        let decls = vec![
            ("Pair", Ex::Ctor("Pair".into(), "Pair".into(), 2)),
            ("h", lam("n", bind("r", call("h", var("n")), pair(var("r"), var("r"))))),
        ];
        let main = lam("u", bind("p", pair(Ex::Lit(Lit::Int(1)), Ex::Lit(Lit::Int(2))), bind("r", call("h", Ex::Lit(Lit::Int(0))), pair(var("r"), var("p")))));
        let (funcs, rc) = counted(with_main(decls, main));
        let (m, lets) = main_lets(&funcs);
        let r = call_var(&lets);
        assert_eq!(rc.cleanups[m].get(&r).map(Vec::as_slice).unwrap_or_default(), &[] as &[Owned]);
    }
}
