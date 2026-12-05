//! Mid-level Native IR simplifier. Runs after lowering and before representation analysis / RC:
//! - Eliminates unused and single-jump `Join`s, and duplicates tiny straight-line joins with alpha-renaming.
//! - Flattens straight-line `Block`s and `Block`s in tail return position.
//! - Fuses `OrdInt` followed by `IsCtor` into direct integer comparisons (`Lt`/`Eq`/`Gt`).
//! - Performs path-sensitive constant folding, branch/constructor pruning, and constructor-field / record-select CSE.
//! - Removes dead pure bindings.
use crate::lower::*;
use std::collections::{HashMap, HashSet};

const TINY_JOIN_NODES: usize = 6;
const MAX_ITERS: usize = 3;

pub fn optimize(mut prog: Program) -> Program {
    let mut nvars = prog.nvars;
    for f in &mut prog.funcs {
        for _ in 0..MAX_ITERS {
            let before = node_count(&f.body);
            let mut body = std::mem::replace(&mut f.body, T::Fail);
            body = simplify_joins(body, &mut nvars);
            body = simp(body, &mut Path { box_label: prog.box_label, ..Path::default() }, &mut nvars);
            let (body2, _) = dce(body);
            f.body = body2;
            if node_count(&f.body) == before { break }
        }
    }
    prog.nvars = nvars;
    prog
}

fn node_count(t: &T) -> usize {
    match t {
        T::Let(_, r, b) => 1 + rhs_nodes(r) + node_count(b),
        T::Tail(r) => 1 + rhs_nodes(r),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => 1 + node_count(b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => 1 + node_count(a) + node_count(b),
        T::Ret(_) | T::Jump(_) | T::Fail => 1,
    }
}

fn rhs_nodes(r: &Rhs) -> usize {
    match r {
        Rhs::Block(t) => node_count(t),
        _ => 0,
    }
}

/// Counts jumps to each `Jn`. `in_block` records any jump that crosses a `Rhs::Block` boundary.
fn count_jumps(t: &T, out: &mut HashMap<Jn, usize>, cross_block: &mut HashSet<Jn>, in_block: bool) {
    match t {
        T::Jump(j) => {
            *out.entry(*j).or_default() += 1;
            if in_block { cross_block.insert(*j); }
        }
        T::Let(_, Rhs::Block(bt), b) => {
            count_jumps(bt, out, cross_block, true);
            count_jumps(b, out, cross_block, in_block);
        }
        T::Tail(Rhs::Block(bt)) => count_jumps(bt, out, cross_block, true),
        T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => count_jumps(b, out, cross_block, in_block),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            count_jumps(a, out, cross_block, in_block);
            count_jumps(b, out, cross_block, in_block);
        }
        T::Tail(_) | T::Ret(_) | T::Fail => {}
    }
}

fn is_tiny_straight(t: &T, budget: &mut usize, allow_alloc: bool) -> bool {
    if *budget == 0 { return false }
    *budget -= 1;
    let allowed = |r: &Rhs| {
        !matches!(r, Rhs::Call(..) | Rhs::Apply(..) | Rhs::Block(..))
            && (allow_alloc || !matches!(r, Rhs::Alloc(..) | Rhs::AllocAt(..)))
    };
    match t {
        T::Let(_, r, b) => allowed(r) && is_tiny_straight(b, budget, allow_alloc),
        T::Tail(r) => allowed(r),
        T::Ret(_) | T::Fail => true,
        _ => false,
    }
}

fn clone_alpha(t: &T, map: &mut HashMap<V, V>, nvars: &mut V) -> T {
    let sub_v = |v: V, map: &HashMap<V, V>| *map.get(&v).unwrap_or(&v);
    let sub_vs = |vs: &[V], map: &HashMap<V, V>| vs.iter().map(|&v| sub_v(v, map)).collect();
    let sub_rhs = |r: &Rhs, map: &mut HashMap<V, V>, nvars: &mut V| -> Rhs {
        match r {
            Rhs::Imm(n) => Rhs::Imm(*n),
            Rhs::Int(n) => Rhs::Int(*n),
            Rhs::Prim(op, a) => Rhs::Prim(*op, sub_vs(a, map)),
            Rhs::Call(f, a) => Rhs::Call(*f, sub_vs(a, map)),
            Rhs::Clo(f, a) => Rhs::Clo(*f, sub_vs(a, map)),
            Rhs::Apply(f, x) => Rhs::Apply(sub_v(*f, map), sub_v(*x, map)),
            Rhs::Alloc(tag, a) => Rhs::Alloc(*tag, sub_vs(a, map)),
            Rhs::AllocAt(tok, tag, a) => Rhs::AllocAt(sub_v(*tok, map), *tag, sub_vs(a, map)),
            Rhs::Field(x, i, sh) => Rhs::Field(sub_v(*x, map), *i, *sh),
            Rhs::Select(x, k) => Rhs::Select(sub_v(*x, map), *k),
            Rhs::Copy(x) => Rhs::Copy(sub_v(*x, map)),
            Rhs::Set(r, k, v) => Rhs::Set(sub_v(*r, map), *k, sub_v(*v, map)),
            Rhs::Block(b) => Rhs::Block(bx(clone_alpha(b, map, nvars))),
            Rhs::Static(i) => Rhs::Static(*i),
            Rhs::Global(i) => Rhs::Global(*i),
            Rhs::SetGlobal(i, v) => Rhs::SetGlobal(*i, sub_v(*v, map)),
            Rhs::DropSpec { x, nf, kept, reuse, mask } => Rhs::DropSpec {
                x: sub_v(*x, map),
                nf: *nf,
                kept: kept.iter().map(|&(v, i)| (sub_v(v, map), i)).collect(),
                reuse: *reuse,
                mask: *mask,
            },
            Rhs::FreeToken(v) => Rhs::FreeToken(sub_v(*v, map)),
            Rhs::Print(v) => Rhs::Print(sub_v(*v, map)),
        }
    };
    match t {
        T::Let(v, r, b) => {
            let r2 = sub_rhs(r, map, nvars);
            *nvars += 1;
            let nv = *nvars;
            let prev = map.insert(*v, nv);
            let b2 = clone_alpha(b, map, nvars);
            match prev {
                Some(old) => { map.insert(*v, old); }
                None => { map.remove(v); }
            }
            T::Let(nv, r2, bx(b2))
        }
        T::Tail(r) => T::Tail(sub_rhs(r, map, nvars)),
        T::Ret(v) => T::Ret(sub_v(*v, map)),
        T::Dup(v, b) => T::Dup(sub_v(*v, map), bx(clone_alpha(b, map, nvars))),
        T::Drop(v, b) => T::Drop(sub_v(*v, map), bx(clone_alpha(b, map, nvars))),
        T::If(c, a, b) => T::If(sub_v(*c, map), bx(clone_alpha(a, map, nvars)), bx(clone_alpha(b, map, nvars))),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(sub_v(*x, map), *tag, *nf, *sole, bx(clone_alpha(a, map, nvars)), bx(clone_alpha(b, map, nvars))),
        T::Cell(x, tag, nf, b) => T::Cell(sub_v(*x, map), *tag, *nf, bx(clone_alpha(b, map, nvars))),
        T::Join(j, jb, m) => T::Join(*j, bx(clone_alpha(jb, map, nvars)), bx(clone_alpha(m, map, nvars))),
        T::Jump(j) => T::Jump(*j),
        T::Fail => T::Fail,
    }
}

fn replace_all_jumps(t: T, j: Jn, jb: &T, nvars: &mut V) -> T {
    match t {
        T::Jump(x) if x == j => clone_alpha(jb, &mut HashMap::new(), nvars),
        T::Let(v, r, b) => T::Let(v, r, bx(replace_all_jumps(*b, j, jb, nvars))),
        T::Dup(v, b) => T::Dup(v, bx(replace_all_jumps(*b, j, jb, nvars))),
        T::Drop(v, b) => T::Drop(v, bx(replace_all_jumps(*b, j, jb, nvars))),
        T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, bx(replace_all_jumps(*b, j, jb, nvars))),
        T::If(c, a, b) => T::If(c, bx(replace_all_jumps(*a, j, jb, nvars)), bx(replace_all_jumps(*b, j, jb, nvars))),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(x, tag, nf, sole, bx(replace_all_jumps(*a, j, jb, nvars)), bx(replace_all_jumps(*b, j, jb, nvars))),
        T::Join(k, kjb, km) => T::Join(k, bx(replace_all_jumps(*kjb, j, jb, nvars)), bx(replace_all_jumps(*km, j, jb, nvars))),
        other => other,
    }
}

fn replace_single_jump(t: T, j: Jn, body: &mut Option<T>) -> T {
    match t {
        T::Jump(x) if x == j => body.take().expect("single jump"),
        T::Let(v, r, b) => T::Let(v, r, bx(replace_single_jump(*b, j, body))),
        T::Dup(v, b) => T::Dup(v, bx(replace_single_jump(*b, j, body))),
        T::Drop(v, b) => T::Drop(v, bx(replace_single_jump(*b, j, body))),
        T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, bx(replace_single_jump(*b, j, body))),
        T::If(c, a, b) => T::If(c, bx(replace_single_jump(*a, j, body)), bx(replace_single_jump(*b, j, body))),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(x, tag, nf, sole, bx(replace_single_jump(*a, j, body)), bx(replace_single_jump(*b, j, body))),
        T::Join(k, kjb, km) => T::Join(k, bx(replace_single_jump(*kjb, j, body)), bx(replace_single_jump(*km, j, body))),
        other => other,
    }
}

fn simplify_joins(t: T, nvars: &mut V) -> T {
    match t {
        T::Let(v, Rhs::Block(bt), b) => T::Let(v, Rhs::Block(bx(simplify_joins(*bt, nvars))), bx(simplify_joins(*b, nvars))),
        T::Let(v, r, b) => T::Let(v, r, bx(simplify_joins(*b, nvars))),
        T::Tail(Rhs::Block(bt)) => T::Tail(Rhs::Block(bx(simplify_joins(*bt, nvars)))),
        T::Dup(v, b) => T::Dup(v, bx(simplify_joins(*b, nvars))),
        T::Drop(v, b) => T::Drop(v, bx(simplify_joins(*b, nvars))),
        T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, bx(simplify_joins(*b, nvars))),
        T::If(c, a, b) => T::If(c, bx(simplify_joins(*a, nvars)), bx(simplify_joins(*b, nvars))),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(x, tag, nf, sole, bx(simplify_joins(*a, nvars)), bx(simplify_joins(*b, nvars))),
        T::Join(j, jb, m) => {
            let jb = simplify_joins(*jb, nvars);
            let m = simplify_joins(*m, nvars);
            let mut counts = HashMap::new();
            let mut cross_block = HashSet::new();
            count_jumps(&m, &mut counts, &mut cross_block, false);
            let n = counts.get(&j).copied().unwrap_or(0);
            if n == 0 {
                return m;
            }
            if !cross_block.contains(&j) {
                if n == 1 {
                    let mut opt_jb = Some(jb);
                    return replace_single_jump(m, j, &mut opt_jb);
                }
                let mut budget = TINY_JOIN_NODES;
                if is_tiny_straight(&jb, &mut budget, n <= 4) {
                    return replace_all_jumps(m, j, &jb, nvars);
                }
            }
            T::Join(j, bx(jb), bx(m))
        }
        other => other,
    }
}

#[derive(Clone, Default)]
struct Path {
    subst: HashMap<V, V>,
    imm: HashMap<V, i64>,
    int: HashMap<V, i64>,
    ord: HashMap<V, ([i64; 3], V, V)>,
    ctor: HashMap<V, (u16, u16)>,
    excl: HashSet<(V, u16)>,
    field: HashMap<(V, u16), V>,
    select: HashMap<(V, i64), V>,
    /// The label of a recursive value's box, a record that is filled in place after it is made.
    box_label: Option<i64>,
}

impl Path {
    fn sub(&self, mut v: V) -> V {
        while let Some(&w) = self.subst.get(&v) {
            if w == v { break }
            v = w;
        }
        v
    }

    fn sub_rhs(&self, r: Rhs) -> Rhs {
        let sv = |v: V| self.sub(v);
        let svs = |vs: Vec<V>| vs.into_iter().map(sv).collect();
        match r {
            Rhs::Prim(op, a) => Rhs::Prim(op, svs(a)),
            Rhs::Call(f, a) => Rhs::Call(f, svs(a)),
            Rhs::Clo(f, a) => Rhs::Clo(f, svs(a)),
            Rhs::Apply(f, x) => Rhs::Apply(sv(f), sv(x)),
            Rhs::Alloc(tag, a) => Rhs::Alloc(tag, svs(a)),
            Rhs::AllocAt(tok, tag, a) => Rhs::AllocAt(sv(tok), tag, svs(a)),
            Rhs::Field(x, i, sh) => Rhs::Field(sv(x), i, sh),
            Rhs::Select(x, k) => Rhs::Select(sv(x), k),
            Rhs::Copy(x) => Rhs::Copy(sv(x)),
            Rhs::Set(r, k, v) => Rhs::Set(sv(r), k, sv(v)),
            Rhs::SetGlobal(i, v) => Rhs::SetGlobal(i, sv(v)),
            Rhs::FreeToken(v) => Rhs::FreeToken(sv(v)),
            Rhs::Print(v) => Rhs::Print(sv(v)),
            other => other,
        }
    }
}

fn straight_block(t: T) -> Result<(Vec<(V, Rhs)>, V), T> {
    let mut lets = vec![];
    let mut cur = t;
    loop {
        match cur {
            T::Let(v, r, b) if !matches!(r, Rhs::Block(_)) => {
                lets.push((v, r));
                cur = *b;
            }
            T::Ret(w) => return Ok((lets, w)),
            other => {
                let mut rebuilt = other;
                for (v, r) in lets.into_iter().rev() {
                    rebuilt = T::Let(v, r, bx(rebuilt));
                }
                return Err(rebuilt);
            }
        }
    }
}

fn fold_prim(op: Op, a: &[V], st: &Path) -> Option<Rhs> {
    match op {
        Op::Not => st.imm.get(&a[0]).map(|&x| Rhs::Imm(if x == TRUE { FALSE } else { TRUE })),
        Op::And => match (st.imm.get(&a[0]), st.imm.get(&a[1])) {
            (Some(&x), Some(&y)) => Some(Rhs::Imm(x & y)),
            (Some(&FALSE), _) | (_, Some(&FALSE)) => Some(Rhs::Imm(FALSE)),
            _ => None,
        },
        Op::Or => match (st.imm.get(&a[0]), st.imm.get(&a[1])) {
            (Some(&x), Some(&y)) => Some(Rhs::Imm(x | y)),
            (Some(&TRUE), _) | (_, Some(&TRUE)) => Some(Rhs::Imm(TRUE)),
            _ => None,
        },
        Op::Add | Op::Sub | Op::Mul => {
            let (&x, &y) = (st.int.get(&a[0])?, st.int.get(&a[1])?);
            let (xi, yi) = (x as i32, y as i32);
            let r = match op {
                Op::Add => xi.wrapping_add(yi),
                Op::Sub => xi.wrapping_sub(yi),
                _ => xi.wrapping_mul(yi),
            };
            Some(Rhs::Int(r as i64))
        }
        Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
            if a[0] == a[1] {
                return Some(Rhs::Imm(if matches!(op, Op::Eq | Op::Le | Op::Ge) { TRUE } else { FALSE }));
            }
            let (&x, &y) = (st.int.get(&a[0])?, st.int.get(&a[1])?);
            let (xi, yi) = (x as i32, y as i32);
            let ok = match op {
                Op::Eq => xi == yi,
                Op::Ne => xi != yi,
                Op::Lt => xi < yi,
                Op::Le => xi <= yi,
                Op::Gt => xi > yi,
                _ => xi >= yi,
            };
            Some(Rhs::Imm(if ok { TRUE } else { FALSE }))
        }
        _ => None,
    }
}

fn simp(t: T, st: &mut Path, nvars: &mut V) -> T {
    match t {
        T::Let(v, r, body) => {
            let r = match r {
                Rhs::Block(inner) => {
                    let mut inner_st = st.clone();
                    let inner2 = simp(*inner, &mut inner_st, nvars);
                    st.select.clear();
                    match straight_block(inner2) {
                        Ok((lets, w)) => {
                            let w = st.sub(w);
                            for (lv, lr) in &lets {
                                match lr {
                                    Rhs::Imm(n) => { st.imm.insert(*lv, *n); }
                                    Rhs::Int(n) => { st.int.insert(*lv, *n); }
                                    _ => {}
                                }
                            }
                            st.subst.insert(v, w);
                            let out = simp(*body, st, nvars);
                            return lets.into_iter().rev().fold(out, |k, (lv, lr)| T::Let(lv, lr, bx(k)));
                        }
                        Err(inner2) => {
                            if let T::Ret(w) = *body {
                                if st.sub(w) == v {
                                    return inner2;
                                }
                            }
                            Rhs::Block(bx(inner2))
                        }
                    }
                }
                other => st.sub_rhs(other),
            };
            let r = match r {
                Rhs::Prim(op, ref a) => fold_prim(op, a, st).unwrap_or(r),
                other => other,
            };
            match &r {
                Rhs::Imm(n) => { st.imm.insert(v, *n); }
                Rhs::Int(n) => { st.int.insert(v, *n); }
                Rhs::Prim(Op::OrdInt, a) => {
                    if let (Some(&lt), Some(&eq), Some(&gt)) = (st.imm.get(&a[0]), st.imm.get(&a[1]), st.imm.get(&a[2])) {
                        if lt != eq && eq != gt && lt != gt {
                            st.ord.insert(v, ([lt, eq, gt], a[3], a[4]));
                        }
                    }
                }
                Rhs::Field(x, i, Some(_)) => {
                    if let Some(&prev) = st.field.get(&(*x, *i)) {
                        st.subst.insert(v, prev);
                        return simp(*body, st, nvars);
                    }
                    st.field.insert((*x, *i), v);
                }
                Rhs::Select(x, k) => {
                    if let Some(&prev) = st.select.get(&(*x, *k)) {
                        st.subst.insert(v, prev);
                        return simp(*body, st, nvars);
                    }
                    st.select.insert((*x, *k), v);
                }
                Rhs::Set(..) | Rhs::Copy(_) | Rhs::Call(..) | Rhs::Apply(..) | Rhs::Prim(..) => {
                    st.select.clear();
                }
                Rhs::Alloc(REC, kv) if !kv.chunks_exact(2).any(|c| st.imm.get(&c[0]).copied() == st.box_label) => {
                    for c in kv.chunks_exact(2) {
                        if let Some(&l) = st.imm.get(&c[0]) { st.select.insert((v, l), c[1]); }
                    }
                }
                Rhs::Alloc(REC, _) => {}
                Rhs::Alloc(tag, fs) => {
                    st.ctor.insert(v, (*tag, fs.len() as u16));
                    for (i, f) in fs.iter().enumerate() { st.field.insert((v, i as u16), *f); }
                }
                _ => {}
            }
            let body = simp(*body, st, nvars);
            if let T::Ret(w) = body {
                if let Rhs::Block(inner) = r {
                    if st.sub(w) == v {
                        return *inner;
                    }
                    return T::Let(v, Rhs::Block(inner), bx(T::Ret(w)));
                }
            }
            T::Let(v, r, bx(body))
        }
        T::If(c, a, b) => {
            let c = st.sub(c);
            match st.imm.get(&c).copied() {
                Some(TRUE) => simp(*a, st, nvars),
                Some(FALSE) => simp(*b, st, nvars),
                _ => {
                    let mut sa = st.clone();
                    let mut sb = st.clone();
                    T::If(c, bx(simp(*a, &mut sa, nvars)), bx(simp(*b, &mut sb, nvars)))
                }
            }
        }
        T::IsCtor(x, tag, nf, sole, a, b) => {
            let x = st.sub(x);
            if nf == 0 {
                if let Some(([lt, eq, gt], lhs, rhs)) = st.ord.get(&x).copied() {
                    let tag_imm = imm(tag as i64);
                    let op = if tag_imm == lt {
                        Some(Op::Lt)
                    } else if tag_imm == eq {
                        Some(Op::Eq)
                    } else if tag_imm == gt {
                        Some(Op::Gt)
                    } else {
                        None
                    };
                    if let Some(op) = op {
                        *nvars += 1;
                        let cv = *nvars;
                        let mut sa = st.clone();
                        let mut sb = st.clone();
                        return T::Let(cv, Rhs::Prim(op, vec![lhs, rhs]), bx(T::If(cv, bx(simp(*a, &mut sa, nvars)), bx(simp(*b, &mut sb, nvars)))));
                    }
                }
            }
            if let Some(&(t, _)) = st.ctor.get(&x) {
                return simp(if t == tag { *a } else { *b }, st, nvars);
            }
            if st.excl.contains(&(x, tag)) {
                return simp(*b, st, nvars);
            }
            let mut sa = st.clone();
            sa.ctor.insert(x, (tag, nf));
            let mut sb = st.clone();
            sb.excl.insert((x, tag));
            T::IsCtor(x, tag, nf, sole, bx(simp(*a, &mut sa, nvars)), bx(simp(*b, &mut sb, nvars)))
        }
        T::Cell(x, tag, nf, b) => {
            let x = st.sub(x);
            if st.ctor.get(&x) == Some(&(tag, nf)) {
                return simp(*b, st, nvars);
            }
            st.ctor.insert(x, (tag, nf));
            T::Cell(x, tag, nf, bx(simp(*b, st, nvars)))
        }
        T::Join(j, jb, m) => {
            let mut sj = st.clone();
            sj.select.clear();
            let jb2 = simp(*jb, &mut sj, nvars);
            let m2 = simp(*m, st, nvars);
            T::Join(j, bx(jb2), bx(m2))
        }
        T::Ret(v) => T::Ret(st.sub(v)),
        T::Tail(Rhs::Block(inner)) => simp(*inner, st, nvars),
        T::Tail(r) => T::Tail(st.sub_rhs(r)),
        T::Dup(v, b) => T::Dup(st.sub(v), bx(simp(*b, st, nvars))),
        T::Drop(v, b) => T::Drop(st.sub(v), bx(simp(*b, st, nvars))),
        T::Jump(j) => T::Jump(j),
        T::Fail => T::Fail,
    }
}

fn is_pure_rhs(r: &Rhs) -> bool {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Field(..) | Rhs::Select(..) | Rhs::Alloc(..) => true,
        Rhs::Prim(op, _) => !op.allocates() && !matches!(op, Op::Serve),
        _ => false,
    }
}

fn rhs_uses(r: &Rhs, out: &mut HashSet<V>) {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) => {}
        Rhs::Prim(_, a) | Rhs::Call(_, a) | Rhs::Clo(_, a) | Rhs::Alloc(_, a) => out.extend(a.iter().copied()),
        Rhs::Apply(f, x) => { out.insert(*f); out.insert(*x); }
        Rhs::AllocAt(t, _, a) => { out.insert(*t); out.extend(a.iter().copied()); }
        Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Copy(x) | Rhs::FreeToken(x) | Rhs::Print(x) | Rhs::SetGlobal(_, x) => { out.insert(*x); }
        Rhs::Set(r, _, v) => { out.insert(*r); out.insert(*v); }
        Rhs::DropSpec { x, kept, .. } => {
            out.insert(*x);
            out.extend(kept.iter().map(|(v, _)| *v));
        }
        Rhs::Block(t) => {
            let mut inner = HashSet::new();
            collect_uses(t, &mut inner);
            out.extend(inner);
        }
    }
}

fn collect_uses(t: &T, out: &mut HashSet<V>) {
    match t {
        T::Let(_, r, b) => { rhs_uses(r, out); collect_uses(b, out); }
        T::Dup(v, b) | T::Drop(v, b) => { out.insert(*v); collect_uses(b, out); }
        T::Cell(_, _, _, b) => collect_uses(b, out),
        T::Ret(v) => { out.insert(*v); }
        T::Tail(r) => rhs_uses(r, out),
        T::If(v, a, b) | T::IsCtor(v, _, _, _, a, b) => { out.insert(*v); collect_uses(a, out); collect_uses(b, out); }
        T::Join(_, jb, m) => { collect_uses(jb, out); collect_uses(m, out); }
        T::Jump(_) | T::Fail => {}
    }
}

fn dce(t: T) -> (T, HashSet<V>) {
    match t {
        T::Let(v, r, b) => {
            let r = match r {
                Rhs::Block(bt) => {
                    let (bt2, _) = dce(*bt);
                    Rhs::Block(bx(bt2))
                }
                other => other,
            };
            let (b2, mut used) = dce(*b);
            if !used.contains(&v) && is_pure_rhs(&r) {
                return (b2, used);
            }
            used.remove(&v);
            rhs_uses(&r, &mut used);
            (T::Let(v, r, bx(b2)), used)
        }
        T::Tail(Rhs::Block(bt)) => {
            let (bt2, used) = dce(*bt);
            (T::Tail(Rhs::Block(bx(bt2))), used)
        }
        T::Tail(r) => {
            let mut used = HashSet::new();
            rhs_uses(&r, &mut used);
            (T::Tail(r), used)
        }
        T::Ret(v) => (T::Ret(v), HashSet::from([v])),
        T::Dup(v, b) => {
            let (b2, mut used) = dce(*b);
            used.insert(v);
            (T::Dup(v, bx(b2)), used)
        }
        T::Drop(v, b) => {
            let (b2, mut used) = dce(*b);
            used.insert(v);
            (T::Drop(v, bx(b2)), used)
        }
        T::Cell(x, tag, nf, b) => {
            let (b2, used) = dce(*b);
            (T::Cell(x, tag, nf, bx(b2)), used)
        }
        T::If(c, a, b) => {
            let (a2, mut ua) = dce(*a);
            let (b2, ub) = dce(*b);
            ua.extend(ub);
            ua.insert(c);
            (T::If(c, bx(a2), bx(b2)), ua)
        }
        T::IsCtor(x, tag, nf, sole, a, b) => {
            let (a2, mut ua) = dce(*a);
            let (b2, ub) = dce(*b);
            ua.extend(ub);
            ua.insert(x);
            (T::IsCtor(x, tag, nf, sole, bx(a2), bx(b2)), ua)
        }
        T::Join(j, jb, m) => {
            let (jb2, mut ujb) = dce(*jb);
            let (m2, um) = dce(*m);
            ujb.extend(um);
            (T::Join(j, bx(jb2), bx(m2)), ujb)
        }
        T::Jump(j) => (T::Jump(j), HashSet::new()),
        T::Fail => (T::Fail, HashSet::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prog_of(body: T, nvars: V) -> Program {
        Program {
            funcs: vec![Func { name: "test".into(), params: vec![1, 2], body, closure: false }],
            statics: vec![],
            ncafs: 0,
            nvars,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
        }
    }

    #[test]
    fn fuses_ord_int_and_removes_unused_joins() {
        // let lt = Imm(1); eq = Imm(5); gt = Imm(3); o = OrdInt(lt, eq, gt, 1, 2)
        // in Join(1, Ret(1), IsCtor(o, 0, 0, Jump(1), Ret(2)))
        let body = T::Let(3, Rhs::Imm(1), bx(
            T::Let(4, Rhs::Imm(5), bx(
                T::Let(5, Rhs::Imm(3), bx(
                    T::Let(6, Rhs::Prim(Op::OrdInt, vec![3, 4, 5, 1, 2]), bx(
                        T::Join(1, bx(T::Ret(1)), bx(
                            T::IsCtor(6, 0, 0, false, bx(T::Jump(1)), bx(T::Ret(2)))
                        ))
                    ))
                ))
            ))
        ));
        let out = optimize(prog_of(body, 6));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("OrdInt"), "OrdInt should be eliminated by DCE: {s}");
        assert!(!s.contains("Join("), "Single-jump Join should be inlined: {s}");
        assert!(s.contains("Prim(Lt, [1, 2])"), "IsCtor(OrdInt, LT) should fuse to Prim(Lt): {s}");
    }

    #[test]
    fn tiny_join_alpha_renames_bindings() {
        let jb = T::Let(10, Rhs::Int(42), bx(T::Tail(Rhs::Alloc(1, vec![10]))));
        let body = T::Join(1, bx(jb), bx(T::If(1, bx(T::Jump(1)), bx(T::Jump(1)))));
        let out = optimize(prog_of(body, 10));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Join("), "Tiny join should be duplicated: {s}");
        assert!(s.contains("Let(11,") && s.contains("Let(12,"), "Alpha-renamed vars 11 & 12 expected: {s}");
    }
}

