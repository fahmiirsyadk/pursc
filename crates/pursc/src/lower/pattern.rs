//! The pattern-match compiler: case alternatives become a decision tree of tests and loads, with clause bodies and
//! shared suffixes as join points.
use super::*;

/// Clauses a `case` may take per clause as decision-tree nodes before it falls back to testing clause by clause.
pub(super) const TREE_NODES: usize = 48;

/// A clause that still has to match: its index and one pattern per live column.
#[derive(Clone)]
pub(super) struct MRow { idx: usize, pats: Vec<Binder> }

/// Values of one column that a row accepts when the column is tested: any, only these sub-patterns, or none.
pub(super) enum Spec { Any, Only(Vec<Binder>), No }

/// Constructor tags (or Bool values) that a column's variable is known not to have, on the path to a node.
pub(super) type Excl = Vec<(V, i64)>;

/// What a join body does before its guards: load a field, or record that a value is a cell of a shape.
pub(super) enum Item { Load(V, Rhs), Cell(V, u16, u16) }

/// State of one `case` while its decision tree is built.
pub(super) struct Mx<'a> { alts: &'a [Alt], roots: Vec<V>, env: Env, run: bool, budget: usize, nodes: usize, over: bool, clause: HashMap<usize, Jn>, clauses: HashSet<Jn>, suffix: HashMap<usize, Jn>, parts: Vec<(usize, Jn, T)> }

/// A pattern without the binders that only name a value: those are bound where the clause body is.
pub(super) fn strip(p: &Binder) -> Binder {
    match p { Binder::Var(_) => Binder::Null, Binder::Named(_, q) => strip(q), q => q.clone() }
}

pub(super) fn splice<X: Clone>(xs: &[X], c: usize, mid: Vec<X>) -> Vec<X> {
    xs[..c].iter().cloned().chain(mid).chain(xs[c + 1..].iter().cloned()).collect()
}

/// Splits the rows by how they fare at column `c`: `yes` rows get the sub-patterns of that column in its place
/// (`k` of them), `no` rows keep their pattern. A wildcard goes to both.
pub(super) fn split(rows: &[MRow], c: usize, k: usize, spec: impl Fn(&Binder) -> Spec) -> (Vec<MRow>, Vec<MRow>) {
    let (mut yes, mut no) = (vec![], vec![]);
    for r in rows {
        match spec(&r.pats[c]) {
            Spec::Any => { yes.push(MRow { idx: r.idx, pats: splice(&r.pats, c, vec![Binder::Null; k]) }); no.push(r.clone()) }
            Spec::Only(subs) => yes.push(MRow { idx: r.idx, pats: splice(&r.pats, c, subs) }),
            Spec::No => no.push(r.clone()),
        }
    }
    (yes, no)
}

/// Loads of the sub-values that some row of `rows` tests; the others are wildcards in every row.
pub(super) fn loads(rows: &[MRow], c: usize, x: V, vs: &[V], rhs: impl Fn(usize, V) -> Rhs) -> Vec<Item> {
    (0..vs.len()).filter(|&i| rows.iter().any(|r| !matches!(r.pats[c + i], Binder::Null))).map(|i| Item::Load(vs[i], rhs(i, x))).collect()
}

pub(super) fn wrap_items(items: Vec<Item>, t: T) -> T {
    items.into_iter().rev().fold(t, |k, it| match it {
        Item::Load(v, r) => T::Let(v, r, bx(k)),
        Item::Cell(x, tag, nf) => T::Cell(x, tag, nf, bx(k)),
    })
}

pub(super) fn count_jumps(t: &mut T, out: &mut HashMap<Jn, usize>) {
    if let T::Jump(j) = *t { *out.entry(j).or_default() += 1 }
    each_child(t, &mut |c| count_jumps(c, out));
}

pub(super) fn replace_jump(t: &mut T, j: Jn, body: &mut Option<T>) {
    if let T::Jump(x) = *t {
        if x == j { *t = body.take().expect("a join point is jumped to once") }
        return;
    }
    each_child(t, &mut |c| replace_jump(c, j, body));
}

/// A clause body that is jumped to once becomes its body at that jump, so the jump and the block go away.
pub(super) fn inline_once(t: &mut T, counts: &HashMap<Jn, usize>, clauses: &HashSet<Jn>) {
    each_child(t, &mut |c| inline_once(c, counts, clauses));
    if let T::Join(j, _, _) = *t {
        if clauses.contains(&j) && counts.get(&j) == Some(&1) {
            let T::Join(_, jb, mut m) = std::mem::replace(t, T::Fail) else { unreachable!() };
            let mut body = Some(*jb);
            replace_jump(&mut m, j, &mut body);
            *t = *m;
        }
    }
}

pub(super) fn wanted(b: &Binder, names: &BTreeSet<String>) -> bool {
    let mut v = vec![];
    binder_names(b, &mut v);
    v.iter().any(|n| names.contains(n))
}

pub(super) fn seen(excl: &Excl, x: V) -> usize { excl.iter().filter(|e| e.0 == x).map(|e| e.1).collect::<BTreeSet<_>>().len() }

impl Lw {
    /// A `case` as a decision tree over the scrutinees: each test on a path is made once, and every clause body is
    /// a shared join point. If the tree grows past `TREE_NODES` per clause, the clauses are tested one by one.
    pub(super) fn chain(&mut self, alts: &[Alt], vs: &[V], env: &Env, run: bool) -> Result<T> {
        let mut cx = Mx { alts, roots: vs.to_vec(), env: env.clone(), run, budget: TREE_NODES * (alts.len() + 1), nodes: 0, over: false, clause: HashMap::new(), clauses: HashSet::new(), suffix: HashMap::new(), parts: vec![] };
        let entry = self.suffix_jn(0, &mut cx)?;
        if cx.over { return self.chain_seq(alts, vs, env, run) }
        cx.parts.sort_by_key(|p| p.0);
        let mut t = cx.parts.into_iter().fold(T::Jump(entry), |m, (_, j, jb)| T::Join(j, bx(jb), bx(m)));
        let mut counts = HashMap::new();
        count_jumps(&mut t, &mut counts);
        inline_once(&mut t, &counts, &cx.clauses);
        Ok(t)
    }

    /// The tree for clauses `i..` (entered after a guard of clause `i - 1` fails), as a join point.
    pub(super) fn suffix_jn(&mut self, i: usize, cx: &mut Mx) -> Result<Jn> {
        if let Some(&j) = cx.suffix.get(&i) { return Ok(j) }
        self.nj += 1;
        let j = self.nj;
        cx.suffix.insert(i, j);
        let rows = (i..cx.alts.len()).map(|k| MRow { idx: k, pats: cx.alts[k].binders.clone() }).collect();
        let t = self.tree(rows, cx.roots.clone(), &Excl::new(), cx)?;
        cx.parts.push((2 * i, j, t));
        Ok(j)
    }

    /// Clause `k`'s body as a join point: it loads its bindings from the scrutinees, then runs its guards.
    /// Guards that all fail continue with the clauses after `k`.
    pub(super) fn clause_jn(&mut self, k: usize, cx: &mut Mx) -> Result<Jn> {
        if let Some(&j) = cx.clause.get(&k) { return Ok(j) }
        self.nj += 1;
        let j = self.nj;
        cx.clause.insert(k, j);
        cx.clauses.insert(j);
        let alt = cx.alts[k].clone();
        let mut names = BTreeSet::new();
        match &alt.body {
            Body::Plain(e) => free(e, &mut vec![], &mut names),
            Body::Guarded(gs) => for (g, e) in gs { free(g, &mut vec![], &mut names); free(e, &mut vec![], &mut names) },
        }
        let (mut env, mut items) = (cx.env.clone(), vec![]);
        for (p, &r) in alt.binders.iter().zip(&cx.roots) { self.bind_pat(p, r, &names, &mut env, &mut items)? }
        let t = match &alt.body {
            Body::Plain(e) => self.tail(e, &env, cx.run)?,
            Body::Guarded(gs) => { let f = self.suffix_jn(k + 1, cx)?; self.guards(gs, &env, f, cx.run)? }
        };
        cx.parts.push((2 * k + 1, j, wrap_items(items, t)));
        Ok(j)
    }

    /// Binds the names of `p`, matched against `x`, that the body uses. The shape of `p` was tested on the path
    /// to the clause, so the fields are loaded without tests.
    pub(super) fn bind_pat(&mut self, p: &Binder, x: V, names: &BTreeSet<String>, env: &mut Env, items: &mut Vec<Item>) -> Result<()> {
        match p {
            Binder::Null | Binder::Lit(_) => {}
            Binder::Var(n) => { if names.contains(n) { env.insert(n.clone(), Local::Val(x)); } }
            Binder::Named(n, q) => {
                if names.contains(n) { env.insert(n.clone(), Local::Val(x)); }
                self.bind_pat(q, x, names, env, items)?;
            }
            Binder::Ctor(c, args) if self.wrap(c) => {
                if let Some(a) = args.first() { self.bind_pat(a, x, names, env, items)? }
            }
            Binder::Ctor(c, args) => {
                let (tag, nf, _) = self.ctor(c)?;
                if nf > 0 { items.push(Item::Cell(x, tag, nf)) }
                for (i, a) in args.iter().enumerate() {
                    if !wanted(a, names) { continue }
                    let f = self.fresh();
                    items.push(Item::Load(f, Rhs::Field(x, i as u16, Some((tag, nf)))));
                    self.bind_pat(a, f, names, env, items)?;
                }
            }
            Binder::Rec(fs) => for (l, a) in fs {
                if !wanted(a, names) { continue }
                let (f, k) = (self.fresh(), self.label(l));
                items.push(Item::Load(f, Rhs::Select(x, k)));
                self.bind_pat(a, f, names, env, items)?;
            },
            Binder::Arr(bs) => for (i, a) in bs.iter().enumerate() {
                if !wanted(a, names) { continue }
                let f = self.fresh();
                items.push(Item::Load(f, Rhs::Field(x, i as u16 + 1, None)));
                self.bind_pat(a, f, names, env, items)?;
            },
        }
        Ok(())
    }

    pub(super) fn ctor(&mut self, c: &str) -> Result<(u16, u16, u16)> {
        let G::Ctor(tag, nf) = self.global(c)? else { bail!("{c} is not a constructor") };
        Ok((tag, nf, self.family[c]))
    }

    /// One node of the decision tree for `rows` over `cols`. The first row's first refutable column is tested, or
    /// the column that the most rows test. A row with no refutable column left is a leaf: its clause runs.
    pub(super) fn tree(&mut self, rows: Vec<MRow>, cols: Vec<V>, excl: &Excl, cx: &mut Mx) -> Result<T> {
        cx.nodes += 1;
        if cx.nodes > cx.budget { cx.over = true; return Ok(T::Fail) }
        if rows.is_empty() { return Ok(T::Fail) }
        let rows: Vec<MRow> = rows.into_iter().map(|r| MRow { idx: r.idx, pats: r.pats.iter().map(strip).collect() }).collect();
        let keep: Vec<usize> = (0..cols.len()).filter(|&c| rows.iter().any(|r| !matches!(r.pats[c], Binder::Null))).collect();
        let cols: Vec<V> = keep.iter().map(|&c| cols[c]).collect();
        let rows: Vec<MRow> = rows.into_iter().map(|r| MRow { idx: r.idx, pats: keep.iter().map(|&c| r.pats[c].clone()).collect() }).collect();
        let refutable = |p: &Binder| !matches!(p, Binder::Null);
        let Some(c) = (0..cols.len()).filter(|&c| refutable(&rows[0].pats[c])).max_by_key(|&c| (rows.iter().filter(|r| refutable(&r.pats[c])).count(), Reverse(c))) else {
            return Ok(T::Jump(self.clause_jn(rows[0].idx, cx)?));
        };
        match rows[0].pats[c].clone() {
            Binder::Ctor(name, _) => self.ctor_node(&rows, &cols, c, excl, cx, &name),
            Binder::Lit(Lit::Bool(b)) => self.bool_node(&rows, &cols, c, excl, cx, b),
            Binder::Lit(Lit::Int(n)) => self.int_node(&rows, &cols, c, excl, cx, n),
            Binder::Lit(Lit::Str(s)) => self.str_node(&rows, &cols, c, excl, cx, &s),
            Binder::Lit(Lit::Num(n)) => self.num_node(&rows, &cols, c, excl, cx, n),
            Binder::Arr(bs) => self.arr_node(&rows, &cols, c, excl, cx, bs.len()),
            Binder::Rec(_) => self.rec_node(&rows, &cols, c, excl, cx),
            Binder::Lit(Lit::Other(t)) => bail!("{t} patterns are not supported yet"),
            _ => unreachable!("refutable patterns only"),
        }
    }

    /// A constructor column. A constructor the path already ruled out is not tested again, and neither is the
    /// last one left: a two-constructor type that is not the first constructor is the second.
    pub(super) fn ctor_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, name: &str) -> Result<T> {
        let (tag, nf, fam) = self.ctor(name)?;
        let x = cols[c];
        if nf > 0 { self.names.cells.insert((x, tag), super::short(name).to_string()); }
        if (nf, fam) == (1, 1) {
            let tags = &self.tags;
            let (yes, _) = split(rows, c, 1, |p| match p {
                Binder::Null => Spec::Any,
                Binder::Ctor(n, args) if tags[n].0 == tag => Spec::Only(args.iter().map(strip).collect()),
                _ => Spec::No,
            });
            return self.tree(yes, splice(cols, c, vec![x]), excl, cx);
        }
        let vs: Vec<V> = (0..nf).map(|_| self.fresh()).collect();
        let tags = &self.tags;
        let (yes, no) = split(rows, c, nf as usize, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Ctor(n, args) if tags[n].0 == tag => Spec::Only(args.iter().map(strip).collect()),
            _ => Spec::No,
        });
        if excl.contains(&(x, tag as i64)) { return self.tree(no, cols.to_vec(), excl, cx) }
        let sole = self.sole.contains(name);
        let items = loads(&yes, c, x, &vs, |i, p| Rhs::Field(p, i as u16, Some((tag, nf))));
        let cols2 = splice(cols, c, vs);
        if (fam as usize).saturating_sub(seen(excl, x)) <= 1 {
            let mut items = items;
            if nf > 0 { items.insert(0, Item::Cell(x, tag, nf)) }
            let t = self.tree(yes, cols2, excl, cx)?;
            return Ok(wrap_items(items, t));
        }
        let then_t = wrap_items(items, self.tree(yes, cols2, excl, cx)?);
        let mut excl2 = excl.clone();
        excl2.push((x, tag as i64));
        let else_t = self.tree(no, cols.to_vec(), &excl2, cx)?;
        Ok(T::IsCtor(x, tag, nf, sole, bx(then_t), bx(else_t)))
    }

    pub(super) fn bool_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, b: bool) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Bool(v)) if *v == b => Spec::Only(vec![]),
            _ => Spec::No,
        });
        if excl.contains(&(x, b as i64)) { return self.tree(no, cols.to_vec(), excl, cx) }
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        if excl.contains(&(x, !b as i64)) { return Ok(then_t) }
        let mut excl2 = excl.clone();
        excl2.push((x, b as i64));
        let else_t = self.tree(no, cols.to_vec(), &excl2, cx)?;
        Ok(if b { T::If(x, bx(then_t), bx(else_t)) } else { T::If(x, bx(else_t), bx(then_t)) })
    }

    pub(super) fn int_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, n: i64) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Int(m)) if *m == n => Spec::Only(vec![]),
            _ => Spec::No,
        });
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (i, t) = (self.fresh(), self.fresh());
        Ok(wrap(vec![(i, Rhs::Int(n as i32 as i64)), (t, Rhs::Prim(Op::Eq, vec![x, i]))], T::If(t, bx(then_t), bx(else_t))))
    }

    pub(super) fn str_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, s: &[u16]) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Str(m)) if m == s => Spec::Only(vec![]),
            _ => Spec::No,
        });
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (lit, i, t) = (self.str_static(s), self.fresh(), self.fresh());
        Ok(wrap(vec![(i, Rhs::Static(lit)), (t, Rhs::Prim(Op::SEq, vec![x, i]))], T::If(t, bx(then_t), bx(else_t))))
    }

    pub(super) fn num_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, n: f64) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Num(m)) if *m == n => Spec::Only(vec![]),
            _ => Spec::No,
        });
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (lit, i, t) = (self.num_static(n), self.fresh(), self.fresh());
        Ok(wrap(vec![(i, Rhs::Static(lit)), (t, Rhs::Prim(num_eq(), vec![x, i]))], T::If(t, bx(then_t), bx(else_t))))
    }

    pub(super) fn arr_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, len: usize) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, len, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Arr(ps) if ps.len() == len => Spec::Only(ps.iter().map(strip).collect()),
            _ => Spec::No,
        });
        let vs: Vec<V> = (0..len).map(|_| self.fresh()).collect();
        let items = loads(&yes, c, x, &vs, |i, p| Rhs::Field(p, i as u16 + 1, None));
        let then_t = wrap_items(items, self.tree(yes, splice(cols, c, vs), excl, cx)?);
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (n, want, ok) = (self.fresh(), self.fresh(), self.fresh());
        Ok(wrap(vec![(n, Rhs::Prim(Op::ALen, vec![x])), (want, Rhs::Imm(imm(len as i64))), (ok, Rhs::Prim(Op::Eq, vec![n, want]))], T::If(ok, bx(then_t), bx(else_t))))
    }

    /// A record column has one shape, so it is only split into its labels.
    pub(super) fn rec_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx) -> Result<T> {
        let x = cols[c];
        let mut labels = BTreeSet::new();
        for r in rows { if let Binder::Rec(fs) = &r.pats[c] { labels.extend(fs.iter().map(|f| f.0.clone())) } }
        let labels: Vec<String> = labels.into_iter().collect();
        let ids: Vec<i64> = labels.iter().map(|l| self.label(l)).collect();
        let (yes, _) = split(rows, c, labels.len(), |p| match p {
            Binder::Null => Spec::Any,
            Binder::Rec(fs) => Spec::Only(labels.iter().map(|l| fs.iter().find(|f| f.0 == *l).map_or(Binder::Null, |f| strip(&f.1))).collect()),
            _ => Spec::No,
        });
        let vs: Vec<V> = labels.iter().map(|_| self.fresh()).collect();
        let items = loads(&yes, c, x, &vs, |i, p| Rhs::Select(p, ids[i]));
        let t = self.tree(yes, splice(cols, c, vs), excl, cx)?;
        Ok(wrap_items(items, t))
    }

    pub(super) fn chain_seq(&mut self, alts: &[Alt], vs: &[V], env: &Env, run: bool) -> Result<T> {
        let Some((a, rest)) = alts.split_first() else { return Ok(T::Fail) };
        let next = self.chain_seq(rest, vs, env, run)?;
        self.nj += 1;
        let j = self.nj;
        let pats = a.binders.iter().cloned().zip(vs.iter().copied()).collect();
        let m = self.matches(pats, env.clone(), &a.body, j, run)?;
        Ok(T::Join(j, bx(next), bx(m)))
    }

    pub(super) fn matches(&mut self, mut pats: Vec<(Binder, V)>, mut env: Env, body: &Body, j: Jn, run: bool) -> Result<T> {
        if pats.is_empty() {
            return match body { Body::Plain(e) => self.tail(e, &env, run), Body::Guarded(gs) => self.guards(gs, &env, j, run) };
        }
        let (p, x) = pats.remove(0);
        Ok(match p {
            Binder::Null => self.matches(pats, env, body, j, run)?,
            Binder::Var(n) => { env.insert(n, Local::Val(x)); self.matches(pats, env, body, j, run)? }
            Binder::Named(n, p) => { env.insert(n, Local::Val(x)); pats.insert(0, (*p, x)); self.matches(pats, env, body, j, run)? }
            Binder::Lit(Lit::Bool(t)) => {
                let (k, f) = (self.matches(pats, env, body, j, run)?, T::Jump(j));
                if t { T::If(x, bx(k), bx(f)) } else { T::If(x, bx(f), bx(k)) }
            }
            Binder::Lit(Lit::Int(n)) => {
                let k = self.matches(pats, env, body, j, run)?;
                let (i, c) = (self.fresh(), self.fresh());
                wrap(vec![(i, Rhs::Int(n as i32 as i64)), (c, Rhs::Prim(Op::Eq, vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Lit(Lit::Other(t)) => bail!("{t} patterns are not supported yet"),
            Binder::Lit(Lit::Str(s)) => {
                let k = self.matches(pats, env, body, j, run)?;
                let (i, c) = (self.fresh(), self.fresh());
                let lit = self.str_static(&s);
                wrap(vec![(i, Rhs::Static(lit)), (c, Rhs::Prim(Op::SEq, vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Lit(Lit::Num(n)) => {
                let k = self.matches(pats, env, body, j, run)?;
                let (i, c) = (self.fresh(), self.fresh());
                let lit = self.num_static(n);
                wrap(vec![(i, Rhs::Static(lit)), (c, Rhs::Prim(num_eq(), vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Rec(fs) => {
                let (mut loads, mut sub) = (vec![], vec![]);
                for (l, a) in fs {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    let k = self.label(&l);
                    loads.push((f, Rhs::Select(x, k)));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j, run)?;
                wrap(loads, k)
            }
            Binder::Arr(bs) => {
                let n = bs.len() as i64;
                let (mut loads, mut sub) = (vec![], vec![]);
                for (i, a) in bs.into_iter().enumerate() {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    loads.push((f, Rhs::Field(x, i as u16 + 1, None)));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j, run)?;
                let (len, want, ok) = (self.fresh(), self.fresh(), self.fresh());
                wrap(vec![(len, Rhs::Prim(Op::ALen, vec![x])), (want, Rhs::Imm(imm(n))), (ok, Rhs::Prim(Op::Eq, vec![len, want]))], T::If(ok, bx(wrap(loads, k)), bx(T::Jump(j))))
            }
            Binder::Ctor(c, args) if self.wrap(&c) => {
                if let Some(a) = args.first() { pats.insert(0, (a.clone(), x)) }
                self.matches(pats, env, body, j, run)?
            }
            Binder::Ctor(c, args) => {
                let G::Ctor(tag, nf) = self.global(&c)? else { bail!("{c} is not a constructor") };
                if nf > 0 { self.names.cells.insert((x, tag), super::short(&c).to_string()); }
                let sole = self.sole.contains(&c);
                let (mut loads, mut sub) = (vec![], vec![]);
                for (i, a) in args.into_iter().enumerate() {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    loads.push((f, Rhs::Field(x, i as u16, Some((tag, nf)))));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j, run)?;
                T::IsCtor(x, tag, nf, sole, bx(wrap(loads, k)), bx(T::Jump(j)))
            }
        })
    }

    pub(super) fn guards(&mut self, gs: &[(Ex, Ex)], env: &Env, j: Jn, run: bool) -> Result<T> {
        let Some(((g, e), rest)) = gs.split_first() else { return Ok(T::Jump(j)) };
        let mut b = vec![];
        let c = self.val(g, env, &mut b)?;
        let (then, els) = (self.tail(e, env, run)?, self.guards(rest, env, j, run)?);
        Ok(wrap(b, T::If(c, bx(then), bx(els))))
    }
}
