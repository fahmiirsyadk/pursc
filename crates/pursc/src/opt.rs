//! Mid-level Native IR simplifier. Runs after lowering and before representation analysis / RC:
//! - Eliminates unused and single-jump `Join`s, and duplicates tiny straight-line joins with alpha-renaming.
//! - Flattens straight-line `Block`s and `Block`s in tail return position.
//! - Fuses `OrdInt` followed by `IsCtor` into direct integer comparisons (`Lt`/`Eq`/`Gt`).
//! - Performs path-sensitive constant folding, branch/constructor pruning, and constructor-field / record-select CSE.
//! - Removes dead pure bindings.
use crate::ir::*;
use std::collections::{HashMap, HashSet};

const TINY_JOIN_NODES: usize = 6;
const MAX_ITERS: usize = 4;

pub fn optimize(mut prog: Program) -> Program {
    let static_clos: HashMap<usize, (usize, Option<usize>)> = prog
        .statics
        .iter()
        .enumerate()
        .filter_map(|(si, st)| {
            let (code, code2) = match st {
                Static::Cell(CLO, ws) => match ws.as_slice() { [SVal::Code(c)] => (*c, None), _ => return None },
                Static::Cell(CLO2, ws) => match ws.as_slice() { [SVal::Code(c), SVal::Code(g)] => (*c, Some(*g)), _ => return None },
                _ => return None,
            };
            let cf = &prog.funcs[code];
            (cf.closure && cf.params.len() == 2).then_some((si, (code, code2)))
        })
        .collect();
    let empty_statics: HashSet<usize> = prog
        .statics
        .iter()
        .enumerate()
        .filter_map(|(i, s)| matches!(s, Static::Str(u) if u.is_empty()).then_some(i))
        .collect();
    let split_ext = crate::foreign::exts().position(|e| e.sym == "rt_str_split");
    let mut nvars = prog.nvars;
    for f in &mut prog.funcs {
        for _ in 0..MAX_ITERS {
            let before = node_count(&f.body);
            let mut body = std::mem::replace(&mut f.body, T::Fail);
            body = simplify_joins(body, &mut nvars);
            let info = SimpInfo { static_clos: &static_clos, empty_statics: &empty_statics };
            body = simp(body, &mut Path { box_label: prog.box_label, ..Path::default() }, &mut nvars, &info);
            body = fuse_sappend3(body);
            if let Some(sx) = split_ext {
                body = specialize_split_mask(body, sx, &mut nvars);
            }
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
        T::Let2(_, _, _, _, b) => 1 + node_count(b),
        T::Tail(r) => 1 + rhs_nodes(r),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => 1 + node_count(b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => 1 + node_count(a) + node_count(b),
        T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => 1,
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
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => count_jumps(b, out, cross_block, in_block),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            count_jumps(a, out, cross_block, in_block);
            count_jumps(b, out, cross_block, in_block);
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Fail => {}
    }
}

fn is_tiny_straight(t: &T, budget: &mut usize, allow_alloc: bool) -> bool {
    if *budget == 0 { return false }
    *budget -= 1;
    let allowed = |r: &Rhs| {
        !matches!(r, Rhs::Call(..) | Rhs::Apply(..) | Rhs::Apply2(..) | Rhs::Block(..))
            && (allow_alloc || !matches!(r, Rhs::Alloc(..) | Rhs::AllocAt(..)))
    };
    match t {
        T::Let(_, r, b) => allowed(r) && is_tiny_straight(b, budget, allow_alloc),
        T::Let2(..) => false,
        T::Tail(r) => allowed(r),
        T::Ret(_) | T::Ret2(..) | T::Fail => true,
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
            Rhs::Apply2(f, x, y) => Rhs::Apply2(sub_v(*f, map), sub_v(*x, map), sub_v(*y, map)),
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
        T::Ret2(a, b) => T::Ret2(sub_v(*a, map), sub_v(*b, map)),
        T::Let2(v0, v1, f, a, b) => {
            let a2 = sub_vs(a, map);
            *nvars += 1;
            let nv0 = *nvars;
            *nvars += 1;
            let nv1 = *nvars;
            let prev0 = map.insert(*v0, nv0);
            let prev1 = map.insert(*v1, nv1);
            let b2 = clone_alpha(b, map, nvars);
            match prev1 {
                Some(old) => { map.insert(*v1, old); }
                None => { map.remove(v1); }
            }
            match prev0 {
                Some(old) => { map.insert(*v0, old); }
                None => { map.remove(v0); }
            }
            T::Let2(nv0, nv1, *f, a2, bx(b2))
        }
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
        T::Let2(v0, v1, f, a, b) => T::Let2(v0, v1, f, a, bx(replace_all_jumps(*b, j, jb, nvars))),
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
        T::Let2(v0, v1, f, a, b) => T::Let2(v0, v1, f, a, bx(replace_single_jump(*b, j, body))),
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
        T::Let2(v0, v1, f, a, b) => T::Let2(v0, v1, f, a, bx(simplify_joins(*b, nvars))),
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
    static_clo: HashMap<V, (usize, Option<usize>)>,
    empty_str: HashSet<V>,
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
            Rhs::Apply(f, x) => {
                let (sf, sx) = (sv(f), sv(x));
                match self.static_clo.get(&sf) {
                    Some(&(code, _)) => Rhs::Call(code, vec![sf, sx]),
                    None => Rhs::Apply(sf, sx),
                }
            }
            Rhs::Apply2(f, x, y) => {
                let (sf, sx, sy) = (sv(f), sv(x), sv(y));
                match self.static_clo.get(&sf) {
                    Some(&(_, Some(g))) => Rhs::Call(g, vec![sf, sx, sy]),
                    _ => Rhs::Apply2(sf, sx, sy),
                }
            }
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

fn may_mutate_rec(t: &T) -> bool {
    match t {
        T::Let(_, r, b) => rhs_may_mutate_rec(r) || may_mutate_rec(b),
        T::Let2(..) => true,
        T::Tail(r) => rhs_may_mutate_rec(r),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => may_mutate_rec(b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            may_mutate_rec(a) || may_mutate_rec(b)
        }
        T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => false,
    }
}

fn rhs_may_mutate_rec(r: &Rhs) -> bool {
    match r {
        Rhs::Set(..) | Rhs::Copy(_) | Rhs::Call(..) | Rhs::Apply(..) | Rhs::Apply2(..) => true,
        Rhs::Prim(op, _) => op.allocates() || matches!(op, Op::Fill(_) | Op::Serve),
        Rhs::Block(t) => may_mutate_rec(t),
        _ => false,
    }
}

fn has_join(t: &T) -> bool {
    match t {
        T::Join(..) => true,
        T::Let(_, Rhs::Block(bt), b) => has_join(bt) || has_join(b),
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => has_join(b),
        T::Tail(Rhs::Block(bt)) => has_join(bt),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) => has_join(a) || has_join(b),
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => false,
    }
}

fn is_small_tail(t: &T, budget: &mut usize) -> bool {
    if *budget == 0 { return false }
    *budget -= 1;
    match t {
        T::Let(_, r, b) => !matches!(r, Rhs::Block(_)) && is_small_tail(b, budget),
        T::Let2(..) => false,
        T::Tail(r) => !matches!(r, Rhs::Block(_)),
        T::Ret(_) | T::Ret2(..) | T::Fail => true,
        _ => false,
    }
}

fn has_tail(t: &T) -> bool {
    match t {
        T::Tail(_) => true,
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => has_tail(b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => has_tail(a) || has_tail(b),
        T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => false,
    }
}

fn ret_count(t: &T) -> usize {
    match t {
        T::Ret(_) => 1,
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => ret_count(b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => ret_count(a) + ret_count(b),
        T::Tail(_) | T::Ret2(..) | T::Jump(_) | T::Fail => 0,
    }
}

fn block_ctor_exits(t: &T, local_ctors: &mut HashSet<V>) -> Option<(usize, bool)> {
    match t {
        T::Let(lv, Rhs::Alloc(tag, _), b) if *tag != REC => {
            local_ctors.insert(*lv);
            block_ctor_exits(b, local_ctors)
        }
        T::Let(lv, Rhs::Imm(_), b) => {
            local_ctors.insert(*lv);
            block_ctor_exits(b, local_ctors)
        }
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => {
            block_ctor_exits(b, local_ctors)
        }
        T::Ret(w) => Some((1, local_ctors.contains(w))),
        T::Tail(Rhs::Alloc(tag, _)) if *tag != REC => Some((1, true)),
        T::Tail(Rhs::Imm(_)) => Some((1, true)),
        T::Tail(_) | T::Ret2(..) | T::Join(..) | T::Jump(_) => None,
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) => {
            let (na, ca) = block_ctor_exits(a, local_ctors)?;
            let (nb, cb) = block_ctor_exits(b, local_ctors)?;
            Some((na + nb, ca || cb))
        }
        T::Fail => Some((0, false)),
    }
}

fn scrutinizes_var(t: &T, target: V, st: &Path) -> bool {
    match t {
        T::IsCtor(x, .., a, b) => st.sub(*x) == target || scrutinizes_var(a, target, st) || scrutinizes_var(b, target, st),
        T::If(_, a, b) | T::Join(_, a, b) => scrutinizes_var(a, target, st) || scrutinizes_var(b, target, st),
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => scrutinizes_var(b, target, st),
        _ => false,
    }
}

fn push_cont_to_exits(t: T, v: V, cont: &T, base_map: &HashMap<V, V>, nvars: &mut V) -> T {
    match t {
        T::Ret(w) => {
            let mut map = base_map.clone();
            map.insert(v, w);
            clone_alpha(cont, &mut map, nvars)
        }
        T::Tail(r) => {
            *nvars += 1;
            let w = *nvars;
            let mut map = base_map.clone();
            map.insert(v, w);
            T::Let(w, r, bx(clone_alpha(cont, &mut map, nvars)))
        }
        T::Let(x, r, b) => T::Let(x, r, bx(push_cont_to_exits(*b, v, cont, base_map, nvars))),
        T::Let2(v0, v1, f, a, b) => T::Let2(v0, v1, f, a, bx(push_cont_to_exits(*b, v, cont, base_map, nvars))),
        T::Dup(x, b) => T::Dup(x, bx(push_cont_to_exits(*b, v, cont, base_map, nvars))),
        T::Drop(x, b) => T::Drop(x, bx(push_cont_to_exits(*b, v, cont, base_map, nvars))),
        T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, bx(push_cont_to_exits(*b, v, cont, base_map, nvars))),
        T::If(c, a, b) => T::If(
            c,
            bx(push_cont_to_exits(*a, v, cont, base_map, nvars)),
            bx(push_cont_to_exits(*b, v, cont, base_map, nvars)),
        ),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(
            x,
            tag,
            nf,
            sole,
            bx(push_cont_to_exits(*a, v, cont, base_map, nvars)),
            bx(push_cont_to_exits(*b, v, cont, base_map, nvars)),
        ),
        other => other,
    }
}

fn uses_var_via_sub(t: &T, target: V, st: &Path) -> bool {
    let mut found = false;
    visit_uses(t, &mut |u| if st.sub(u) == target { found = true; });
    found
}

enum StraightExit { Ret(V), Tail(Rhs) }

fn straight_block(t: T) -> Result<(Vec<(V, Rhs)>, StraightExit), T> {
    let mut lets = vec![];
    let mut cur = t;
    loop {
        match cur {
            T::Let(v, r, b) => {
                lets.push((v, r));
                cur = *b;
            }
            T::Ret(w) => return Ok((lets, StraightExit::Ret(w))),
            T::Tail(r) if !matches!(r, Rhs::Block(_)) => return Ok((lets, StraightExit::Tail(r))),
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

struct SimpInfo<'a> {
    static_clos: &'a HashMap<usize, (usize, Option<usize>)>,
    empty_statics: &'a HashSet<usize>,
}

fn record_let_facts(v: V, r: &Rhs, st: &mut Path, info: &SimpInfo) {
    match r {
        Rhs::Imm(n) => { st.imm.insert(v, *n); }
        Rhs::Int(n) => { st.int.insert(v, *n); }
        Rhs::Static(si) => {
            if let Some(&code) = info.static_clos.get(si) {
                st.static_clo.insert(v, code);
            }
            if info.empty_statics.contains(si) {
                st.empty_str.insert(v);
            }
        }
        _ => {}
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

fn simp(t: T, st: &mut Path, nvars: &mut V, info: &SimpInfo) -> T {
    match t {
        T::Let(v, r, body) => {
            let r = match r {
                Rhs::Block(inner) => {
                    let mut inner_st = st.clone();
                    let inner2 = simp(*inner, &mut inner_st, nvars, info);
                    if may_mutate_rec(&inner2) {
                        st.select.clear();
                    }
                    match straight_block(inner2) {
                        Ok((lets, StraightExit::Ret(w))) => {
                            let w = st.sub(w);
                            for (lv, lr) in &lets {
                                record_let_facts(*lv, lr, st, info);
                            }
                            st.subst.insert(v, w);
                            let out = simp(*body, st, nvars, info);
                            return lets.into_iter().rev().fold(out, |k, (lv, lr)| T::Let(lv, lr, bx(k)));
                        }
                        Ok((lets, StraightExit::Tail(tail_r))) => {
                            for (lv, lr) in &lets {
                                record_let_facts(*lv, lr, st, info);
                            }
                            let out = simp(T::Let(v, tail_r, body), st, nvars, info);
                            return lets.into_iter().rev().fold(out, |k, (lv, lr)| T::Let(lv, lr, bx(k)));
                        }
                        Err(T::If(c, then_t, else_t))
                            if node_count(&body) <= 36
                                && !has_join(&body)
                                && uses_var_via_sub(&body, st.sub(c), st) =>
                        {
                            let c = st.sub(c);
                            *nvars += 1;
                            let v_else = *nvars;
                            let body_else = clone_alpha(&body, &mut HashMap::from([(v, v_else)]), nvars);
                            let mut sa = st.clone();
                            sa.imm.insert(c, TRUE);
                            let a_br = simp(T::Let(v, Rhs::Block(then_t), body), &mut sa, nvars, info);
                            let mut sb = st.clone();
                            sb.imm.insert(c, FALSE);
                            let b_br = simp(T::Let(v_else, Rhs::Block(else_t), bx(body_else)), &mut sb, nvars, info);
                            return T::If(c, bx(a_br), bx(b_br));
                        }
                        Err(inner2) => {
                            if let T::Ret(w) = *body {
                                if st.sub(w) == v {
                                    return inner2;
                                }
                            }
                            let mut budget = 4;
                            if is_small_tail(&body, &mut budget)
                                && !has_tail(&inner2)
                                && !has_join(&inner2)
                                && (1..=8).contains(&ret_count(&inner2))
                            {
                                let base_map: HashMap<V, V> =
                                    st.subst.keys().filter(|&&k| k != v).map(|&k| (k, st.sub(k))).collect();
                                return push_cont_to_exits(inner2, v, &body, &base_map, nvars);
                            }
                            if scrutinizes_var(&body, v, st) && !has_join(&body) && !has_join(&inner2) {
                                let nodes = node_count(&body);
                                if let Some((n, true)) = block_ctor_exits(&inner2, &mut HashSet::new()) {
                                    if (nodes <= 28 && (1..=8).contains(&n)) || (nodes <= 64 && (1..=2).contains(&n)) {
                                        let base_map: HashMap<V, V> =
                                            st.subst.keys().filter(|&&k| k != v).map(|&k| (k, st.sub(k))).collect();
                                        return push_cont_to_exits(inner2, v, &body, &base_map, nvars);
                                    }
                                }
                            }
                            Rhs::Block(bx(inner2))
                        }
                    }
                }
                other => st.sub_rhs(other),
            };
            let r = match r {
                Rhs::Prim(Op::SEq, ref a) => {
                    match (st.empty_str.contains(&a[0]), st.empty_str.contains(&a[1])) {
                        (true, true) => Rhs::Imm(TRUE),
                        (true, false) => Rhs::Prim(Op::SEmpty, vec![a[1]]),
                        (false, true) => Rhs::Prim(Op::SEmpty, vec![a[0]]),
                        (false, false) => r,
                    }
                }
                Rhs::Prim(op, ref a) => fold_prim(op, a, st).unwrap_or(r),
                other => other,
            };
            let bool_alias = match &r {
                Rhs::Prim(Op::Or, a) => {
                    if st.imm.get(&a[0]) == Some(&FALSE) { Some(a[1]) }
                    else if st.imm.get(&a[1]) == Some(&FALSE) { Some(a[0]) }
                    else { None }
                }
                Rhs::Prim(Op::And, a) => {
                    if st.imm.get(&a[0]) == Some(&TRUE) { Some(a[1]) }
                    else if st.imm.get(&a[1]) == Some(&TRUE) { Some(a[0]) }
                    else { None }
                }
                _ => None,
            };
            if let Some(alias) = bool_alias {
                st.subst.insert(v, alias);
                return simp(*body, st, nvars, info);
            }
            match &r {
                Rhs::Imm(n) => { st.imm.insert(v, *n); }
                Rhs::Int(n) => { st.int.insert(v, *n); }
                Rhs::Static(si) => {
                    if let Some(&code) = info.static_clos.get(si) { st.static_clo.insert(v, code); }
                    if info.empty_statics.contains(si) { st.empty_str.insert(v); }
                }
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
                        return simp(*body, st, nvars, info);
                    }
                    st.field.insert((*x, *i), v);
                }
                Rhs::Select(x, k) => {
                    if let Some(&prev) = st.select.get(&(*x, *k)) {
                        st.subst.insert(v, prev);
                        return simp(*body, st, nvars, info);
                    }
                    st.select.insert((*x, *k), v);
                }
                Rhs::Set(..) | Rhs::Copy(_) | Rhs::Call(..) | Rhs::Apply(..) | Rhs::Apply2(..) => {
                    st.select.clear();
                }
                Rhs::Prim(op, _) if op.allocates() || matches!(op, Op::Fill(_) | Op::Serve) => {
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
            let body = simp(*body, st, nvars, info);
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
        T::Let2(v0, v1, f, a, b) => {
            let a = a.into_iter().map(|x| st.sub(x)).collect();
            st.select.clear();
            T::Let2(v0, v1, f, a, bx(simp(*b, st, nvars, info)))
        }
        T::If(c, a, b) => {
            let c = st.sub(c);
            match st.imm.get(&c).copied() {
                Some(TRUE) => simp(*a, st, nvars, info),
                Some(FALSE) => simp(*b, st, nvars, info),
                _ => {
                    let mut sa = st.clone();
                    sa.imm.insert(c, TRUE);
                    let mut sb = st.clone();
                    sb.imm.insert(c, FALSE);
                    T::If(c, bx(simp(*a, &mut sa, nvars, info)), bx(simp(*b, &mut sb, nvars, info)))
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
                        return T::Let(cv, Rhs::Prim(op, vec![lhs, rhs]), bx(T::If(cv, bx(simp(*a, &mut sa, nvars, info)), bx(simp(*b, &mut sb, nvars, info)))));
                    }
                }
                if let Some(&val) = st.imm.get(&x) {
                    return simp(if val == imm(tag as i64) { *a } else { *b }, st, nvars, info);
                }
            }
            if let Some(&(t, _)) = st.ctor.get(&x) {
                return simp(if t == tag { *a } else { *b }, st, nvars, info);
            }
            if st.excl.contains(&(x, tag)) {
                return simp(*b, st, nvars, info);
            }
            let mut sa = st.clone();
            sa.ctor.insert(x, (tag, nf));
            let mut sb = st.clone();
            sb.excl.insert((x, tag));
            T::IsCtor(x, tag, nf, sole, bx(simp(*a, &mut sa, nvars, info)), bx(simp(*b, &mut sb, nvars, info)))
        }
        T::Cell(x, tag, nf, b) => {
            let x = st.sub(x);
            if st.ctor.get(&x) == Some(&(tag, nf)) {
                return simp(*b, st, nvars, info);
            }
            st.ctor.insert(x, (tag, nf));
            T::Cell(x, tag, nf, bx(simp(*b, st, nvars, info)))
        }
        T::Join(j, jb, m) => {
            let mut sj = st.clone();
            sj.select.clear();
            let jb2 = simp(*jb, &mut sj, nvars, info);
            let m2 = simp(*m, st, nvars, info);
            T::Join(j, bx(jb2), bx(m2))
        }
        T::Ret(v) => T::Ret(st.sub(v)),
        T::Ret2(a, b) => T::Ret2(st.sub(a), st.sub(b)),
        T::Tail(Rhs::Block(inner)) => simp(*inner, st, nvars, info),
        T::Tail(r) => T::Tail(st.sub_rhs(r)),
        T::Dup(v, b) => T::Dup(st.sub(v), bx(simp(*b, st, nvars, info))),
        T::Drop(v, b) => T::Drop(st.sub(v), bx(simp(*b, st, nvars, info))),
        T::Jump(j) => T::Jump(j),
        T::Fail => T::Fail,
    }
}

fn is_pure_rhs(r: &Rhs) -> bool {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Field(..) | Rhs::Select(..) | Rhs::Alloc(..) => true,
        Rhs::Prim(op, _) => (!op.allocates() || matches!(op, Op::AIdx)) && !matches!(op, Op::Serve),
        _ => false,
    }
}

fn visit_rhs_uses(r: &Rhs, f: &mut impl FnMut(V)) {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) => {}
        Rhs::Prim(_, a) | Rhs::Call(_, a) | Rhs::Clo(_, a) | Rhs::Alloc(_, a) => a.iter().copied().for_each(&mut *f),
        Rhs::Apply(g, x) => { f(*g); f(*x); }
        Rhs::Apply2(g, x, y) => { f(*g); f(*x); f(*y); }
        Rhs::AllocAt(t, _, a) => { f(*t); a.iter().copied().for_each(&mut *f); }
        Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Copy(x) | Rhs::FreeToken(x) | Rhs::Print(x) | Rhs::SetGlobal(_, x) => f(*x),
        Rhs::Set(r, _, v) => { f(*r); f(*v); }
        Rhs::DropSpec { x, kept, .. } => {
            f(*x);
            for &(v, _) in kept { f(v); }
        }
        Rhs::Block(t) => visit_uses(t, f),
    }
}

fn visit_uses(t: &T, f: &mut impl FnMut(V)) {
    match t {
        T::Let(_, r, b) => { visit_rhs_uses(r, f); visit_uses(b, f); }
        T::Let2(_, _, _, a, b) => { a.iter().copied().for_each(&mut *f); visit_uses(b, f); }
        T::Dup(v, b) | T::Drop(v, b) => { f(*v); visit_uses(b, f); }
        T::Cell(_, _, _, b) => visit_uses(b, f),
        T::Ret(v) => f(*v),
        T::Ret2(a, b) => { f(*a); f(*b); }
        T::Tail(r) => visit_rhs_uses(r, f),
        T::If(v, a, b) | T::IsCtor(v, _, _, _, a, b) => { f(*v); visit_uses(a, f); visit_uses(b, f); }
        T::Join(_, jb, m) => { visit_uses(jb, f); visit_uses(m, f); }
        T::Jump(_) | T::Fail => {}
    }
}

fn rhs_uses(r: &Rhs, out: &mut HashSet<V>) {
    visit_rhs_uses(r, &mut |v| { out.insert(v); });
}

fn map_children(t: T, f: &mut impl FnMut(T) -> T) -> T {
    match t {
        T::Let(v, r, b) => {
            let r = match r {
                Rhs::Block(bt) => Rhs::Block(bx(f(*bt))),
                other => other,
            };
            T::Let(v, r, bx(f(*b)))
        }
        T::Let2(v0, v1, g, a, b) => T::Let2(v0, v1, g, a, bx(f(*b))),
        T::Tail(Rhs::Block(bt)) => T::Tail(Rhs::Block(bx(f(*bt)))),
        T::Dup(v, b) => T::Dup(v, bx(f(*b))),
        T::Drop(v, b) => T::Drop(v, bx(f(*b))),
        T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, bx(f(*b))),
        T::If(c, a, b) => T::If(c, bx(f(*a)), bx(f(*b))),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(x, tag, nf, sole, bx(f(*a)), bx(f(*b))),
        T::Join(j, jb, m) => T::Join(j, bx(f(*jb)), bx(f(*m))),
        other => other,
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
        T::Ret2(a, b) => (T::Ret2(a, b), HashSet::from([a, b])),
        T::Let2(v0, v1, f, a, b) => {
            let (b2, mut used) = dce(*b);
            used.remove(&v0);
            used.remove(&v1);
            used.extend(a.iter().copied());
            (T::Let2(v0, v1, f, a, bx(b2)), used)
        }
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
            funcs: vec![Func { name: "test".into(), params: vec![1, 2], body, closure: false, ret2: false }],
            statics: vec![],
            ncafs: 0,
            nvars,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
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

    #[test]
    fn flattens_nested_blocks_and_folds_bool_identities() {
        // let b1 = Block(let a = 1 in Ret(a))
        // let x = Block(let inner = b1; y = inner + 2 in Ret(y))
        // let f = Imm(FALSE); z = Or(f, 1)
        // in Ret(z)
        let inner_blk = Rhs::Block(bx(T::Let(10, Rhs::Int(1), bx(T::Ret(10)))));
        let outer_blk = Rhs::Block(bx(
            T::Let(11, inner_blk, bx(
                T::Let(12, Rhs::Int(2), bx(
                    T::Let(13, Rhs::Prim(Op::Add, vec![11, 12]), bx(T::Ret(13)))
                ))
            ))
        ));
        let body = T::Let(14, outer_blk, bx(
            T::Let(15, Rhs::Imm(FALSE), bx(
                T::Let(16, Rhs::Prim(Op::Or, vec![15, 1]), bx(T::Ret(16)))
            ))
        ));
        let out = optimize(prog_of(body, 16));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Block("), "Nested straight blocks should flatten: {s}");
        assert!(!s.contains("Prim(Or"), "Or(FALSE, 1) should fold to 1: {s}");
        assert!(s.contains("Ret(1)"), "Folded Or(FALSE, 1) should return param 1: {s}");
    }

    #[test]
    fn splits_correlated_block_if() {
        // let x = Block(If(1, Ret(2), let k = Int(10) in Ret(k)))
        // let c = If(1, Int(1), Int(2))  [via Let(_, Block(If(1, ..)))]
        // Simplified test: x = Block(If(1, Ret(2), Ret(2))); or = Or(1, 2); y = Block(If(or, Ret(x), Ret(2))) in Ret(y)
        let b1 = Rhs::Block(bx(T::If(1, bx(T::Ret(2)), bx(T::Let(10, Rhs::Int(9), bx(T::Ret(10)))))));
        let b2 = Rhs::Block(bx(T::If(11, bx(T::Let(12, Rhs::Int(1), bx(T::Ret(12)))), bx(T::Let(13, Rhs::Int(2), bx(T::Ret(13)))))));
        let body = T::Let(14, b1, bx(
            T::Let(11, Rhs::Prim(Op::Or, vec![1, 2]), bx(
                T::Let(15, b2, bx(T::Tail(Rhs::Alloc(1, vec![14, 15]))))
            ))
        ));
        let out = optimize(prog_of(body, 15));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Prim(Or"), "Or should simplify in both branches: {s}");
        assert!(s.starts_with("If(1,"), "Outer If(1, ..) should hoist: {s}");
        assert!(s.contains("If(2,"), "Else branch should fold Or(FALSE, 2) into If(2, ..): {s}");
    }

    #[test]
    fn preserves_block_ending_in_tail_without_dropping_cont() {
        let inner = T::Tail(Rhs::Call(0, vec![1]));
        let body = T::Let(10, Rhs::Block(bx(inner)), bx(T::Tail(Rhs::Print(2))));
        let out = optimize(prog_of(body, 10));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(s.contains("Print(2)"), "Continuation after tail-exiting Block must be preserved: {s}");
    }

    #[test]
    fn deforests_ctor_allocated_inside_block() {
        let blk = T::If(
            1,
            bx(T::Tail(Rhs::Alloc(1, vec![2]))),
            bx(T::Let(
                10,
                Rhs::Int(99),
                bx(T::Tail(Rhs::Alloc(0, vec![10]))),
            )),
        );
        let cont = T::IsCtor(
            11,
            0,
            1,
            false,
            bx(T::Let(12, Rhs::Field(11, 0, Some((0, 1))), bx(T::Tail(Rhs::Call(0, vec![1, 12]))))),
            bx(T::Let(
                13,
                Rhs::Field(11, 0, Some((1, 1))),
                bx(T::Cell(11, 1, 1, bx(T::Ret(13)))),
            )),
        );
        let body = T::Let(11, Rhs::Block(bx(blk)), bx(cont));
        let out = optimize(prog_of(body, 13));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Alloc("), "Short-lived constructors should be deforested: {s}");
        assert!(!s.contains("IsCtor("), "IsCtor on known Block allocations should fold: {s}");
        assert!(s.contains("Call(0, [1, 10])") && s.contains("Ret(2)"), "Payload vars should flow directly: {s}");
    }

    #[test]
    fn deforests_block_ctor_scrutinized_inside_nested_if() {
        let blk = T::If(1, bx(T::Tail(Rhs::Alloc(1, vec![2]))), bx(T::Tail(Rhs::Imm(1))));
        let inner_scrut = T::IsCtor(
            11,
            1,
            1,
            false,
            bx(T::Let(12, Rhs::Field(11, 0, Some((1, 1))), bx(T::Cell(11, 1, 1, bx(T::Ret(12)))))),
            bx(T::Ret(2)),
        );
        let cont = T::If(1, bx(inner_scrut), bx(T::Ret(2)));
        let out = optimize(prog_of(T::Let(11, Rhs::Block(bx(blk)), bx(cont)), 12));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Alloc(") && !s.contains("IsCtor("), "Nested IsCtor should deforest: {s}");
    }

    #[test]
    fn flattens_tail_block_and_devirtualizes_static_closure() {
        let blk = T::Let(10, Rhs::Int(5), bx(T::Tail(Rhs::Call(0, vec![10, 2]))));
        let body = T::Let(
            11,
            Rhs::Block(bx(blk)),
            bx(T::Let(
                12,
                Rhs::Static(0),
                bx(T::Tail(Rhs::Apply(12, 11))),
            )),
        );
        let clo = Func { name: "stage".into(), params: vec![1, 2], body: T::Ret(2), closure: true, ret2: false };
        let main_fn = Func { name: "test".into(), params: vec![1, 2], body, closure: false, ret2: false };
        let out = optimize(Program {
            funcs: vec![main_fn, clo],
            statics: vec![Static::Cell(CLO, vec![SVal::Code(1)])],
            ncafs: 0,
            nvars: 12,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        });
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Block("), "Block ending in Tail(Call) should flatten: {s}");
        assert!(s.contains("Let(11, Call(0, [10, 2])"), "Flattened call binding expected: {s}");
        assert!(!s.contains("Apply(") && s.contains("Call(1, [12, 11])"), "Static closure Apply should devirtualize: {s}");
    }

    #[test]
    fn devirtualizes_two_argument_apply_of_static_clo2() {
        let body = T::Let(12, Rhs::Static(0), bx(T::Let(13, Rhs::Apply2(12, 1, 2), bx(T::Tail(Rhs::Apply2(12, 13, 2))))));
        let stage = Func { name: "stage".into(), params: vec![3, 4], body: T::Ret(4), closure: true, ret2: false };
        let stage2 = Func { name: "stage_2".into(), params: vec![5, 6, 7], body: T::Ret(7), closure: true, ret2: false };
        let main_fn = Func { name: "test".into(), params: vec![1, 2], body, closure: false, ret2: false };
        let mut entry2 = HashMap::new();
        entry2.insert(1, 2);
        let out = optimize(Program {
            funcs: vec![main_fn, stage, stage2],
            statics: vec![Static::Cell(CLO2, vec![SVal::Code(1), SVal::Code(2)])],
            ncafs: 0,
            nvars: 13,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2,
        });
        let s = format!("{:?}", out.funcs[0].body);
        assert!(!s.contains("Apply2(") && s.contains("Call(2, [12, 1, 2])") && s.contains("Call(2, [12, 13, 2])"), "Static CLO2 Apply2 should call its two-argument code: {s}");
    }

    #[test]
    fn fuses_chained_sappend_into_sappend3() {
        let body = T::Let(
            10,
            Rhs::Prim(Op::SAppend, vec![1, 2]),
            bx(T::Let(
                11,
                Rhs::Static(0),
                bx(T::Let(
                    12,
                    Rhs::Prim(Op::SAppend, vec![10, 11]),
                    bx(T::Ret(12)),
                )),
            )),
        );
        let opt_with_x = |body| {
            optimize(Program {
                funcs: vec![Func { name: "test".into(), params: vec![1, 2], body, closure: false, ret2: false }],
                statics: vec![Static::Str(vec![b'x' as u16])],
                ncafs: 0,
                nvars: 12,
                missing: Default::default(),
                user_exts: vec![],
                user_libs: vec![],
                box_label: None,
                origins: Default::default(), names: Default::default(), entry2: Default::default(),
            })
        };
        let out = opt_with_x(body);
        let s = format!("{:?}", out.funcs[0].body);
        assert!(s.contains("SAppend3"), "left-chained SAppend should fuse into SAppend3: {s}");
        assert!(!s.contains("SAppend,"), "old SAppend should be eliminated: {s}");

        // Right-associated `a <> (b <> c)` (PureScript's `infixr 5 <>`).
        let r_body = T::Let(
            10,
            Rhs::Static(0),
            bx(T::Let(
                11,
                Rhs::Prim(Op::SAppend, vec![10, 2]),
                bx(T::Let(
                    12,
                    Rhs::Prim(Op::SAppend, vec![1, 11]),
                    bx(T::Ret(12)),
                )),
            )),
        );
        let r_out = opt_with_x(r_body);
        let rs = format!("{:?}", r_out.funcs[0].body);
        assert!(rs.contains("Prim(SAppend3, [1, 10, 2])"), "right-chained SAppend should fuse into SAppend3: {rs}");
        assert!(!rs.contains("SAppend,"), "old right SAppend should be eliminated: {rs}");
    }

    #[test]
    fn specializes_non_escaping_split_to_split_mask() {
        let split_ext = crate::foreign::exts().position(|e| e.sym == "rt_str_split").unwrap();
        let body = T::Let(
            10,
            Rhs::Prim(Op::Ext(split_ext), vec![1, 2]),
            bx(T::Let(
                11,
                Rhs::Prim(Op::ALen, vec![10]),
                bx(T::Let(
                    12,
                    Rhs::Int(1),
                    bx(T::Let(
                        13,
                        Rhs::Prim(Op::Lt, vec![12, 11]),
                        bx(T::If(
                            13,
                            bx(T::Let(14, Rhs::Prim(Op::AIdx, vec![10, 12]), bx(T::Ret(14)))),
                            bx(T::Ret(2)),
                        )),
                    )),
                )),
            )),
        );
        let out = optimize(prog_of(body, 14));
        let s = format!("{:?}", out.funcs[0].body);
        assert!(s.contains("SplitMask"), "non-escaping indexed split should specialize to SplitMask: {s}");
        assert!(!s.contains("Ext("), "rt_str_split Ext should be replaced: {s}");
    }
}

fn fuse_sappend3(t: T) -> T {
    fn fuse_args(v: V, a: &[V], c: &[V]) -> Option<Vec<V>> {
        if c[0] == v && c[1] != v { Some(vec![a[0], a[1], c[1]]) }
        else if c[1] == v && c[0] != v { Some(vec![c[0], a[0], a[1]]) }
        else { None }
    }
    fn wrap(hoisted: Vec<(V, Rhs)>, inner: T) -> T {
        hoisted.into_iter().rev().fold(inner, |k, (lv, lr)| T::Let(lv, lr, bx(k)))
    }
    fn go(t: T, uses: &HashMap<V, usize>) -> T {
        match t {
            T::Let(v, Rhs::Prim(Op::SAppend, a), b) if uses.get(&v) == Some(&1) => {
                let mut hoisted = vec![];
                let mut cur = *b;
                loop {
                    match cur {
                        T::Let(lv, lr @ (Rhs::Static(_) | Rhs::Imm(_) | Rhs::Int(_)), next) => {
                            hoisted.push((lv, lr));
                            cur = *next;
                        }
                        T::Let(w, Rhs::Prim(Op::SAppend, c), rest) if fuse_args(v, &a, &c).is_some() => {
                            let fused = T::Let(w, Rhs::Prim(Op::SAppend3, fuse_args(v, &a, &c).unwrap()), rest);
                            return go(wrap(hoisted, fused), uses);
                        }
                        T::Tail(Rhs::Prim(Op::SAppend, c)) if fuse_args(v, &a, &c).is_some() => {
                            return wrap(hoisted, T::Tail(Rhs::Prim(Op::SAppend3, fuse_args(v, &a, &c).unwrap())));
                        }
                        other => return T::Let(v, Rhs::Prim(Op::SAppend, a), bx(go(wrap(hoisted, other), uses))),
                    }
                }
            }
            other => map_children(other, &mut |sub| go(sub, uses)),
        }
    }
    let mut uses = HashMap::new();
    visit_uses(&t, &mut |v| *uses.entry(v).or_default() += 1);
    go(t, &uses)
}

fn analyze_split_uses(
    t: &T,
    arr: V,
    len_vars: &mut HashSet<V>,
    ints: &mut HashMap<V, i64>,
    max_k: &mut i64,
    mask: &mut u64,
) -> bool {
    let mentions = |vs: &[V], set: &HashSet<V>| vs.iter().any(|x| *x == arr || set.contains(x));
    let check_rhs_escape = |r: &Rhs| -> bool {
        let mut esc = false;
        visit_rhs_uses(r, &mut |x| if x == arr || len_vars.contains(&x) { esc = true; });
        esc
    };
    match t {
        T::Let(v, r, b) => {
            match r {
                Rhs::Int(n) => { ints.insert(*v, *n); }
                Rhs::Prim(Op::ALen, a) if a[0] == arr => { len_vars.insert(*v); }
                Rhs::Prim(Op::AIdx, a) if a[0] == arr => {
                    let Some(&k) = ints.get(&a[1]) else { return false };
                    if !(0..60).contains(&k) { return false; }
                    *max_k = (*max_k).max(k);
                    *mask |= 1u64 << k;
                }
                Rhs::Prim(op @ (Op::Lt | Op::Le | Op::Gt | Op::Ge), a) if mentions(a, len_vars) => {
                    if a[0] == arr || a[1] == arr { return false; }
                    let need = match (len_vars.contains(&a[0]), len_vars.contains(&a[1]), op) {
                        (false, true, Op::Lt) | (true, false, Op::Gt) => ints.get(&a[0]).or_else(|| ints.get(&a[1])).copied(),
                        (false, true, Op::Le) | (true, false, Op::Ge) => ints.get(&a[0]).or_else(|| ints.get(&a[1])).copied().map(|k| k - 1),
                        _ => None,
                    };
                    let Some(k) = need else { return false };
                    if !(0..60).contains(&k) { return false; }
                    *max_k = (*max_k).max(k);
                }
                Rhs::Block(bt) => {
                    if !analyze_split_uses(bt, arr, len_vars, ints, max_k, mask) { return false; }
                }
                other => {
                    if check_rhs_escape(other) { return false; }
                }
            }
            analyze_split_uses(b, arr, len_vars, ints, max_k, mask)
        }
        T::Let2(_, _, _, a, b) => !mentions(a, len_vars) && analyze_split_uses(b, arr, len_vars, ints, max_k, mask),
        T::Dup(v, b) | T::Drop(v, b) => *v != arr && !len_vars.contains(v) && analyze_split_uses(b, arr, len_vars, ints, max_k, mask),
        T::Cell(_, _, _, b) => analyze_split_uses(b, arr, len_vars, ints, max_k, mask),
        T::If(c, a, b) | T::IsCtor(c, _, _, _, a, b) => {
            *c != arr && !len_vars.contains(c)
                && analyze_split_uses(a, arr, len_vars, ints, max_k, mask)
                && analyze_split_uses(b, arr, len_vars, ints, max_k, mask)
        }
        T::Join(_, jb, m) => {
            analyze_split_uses(jb, arr, len_vars, ints, max_k, mask)
                && analyze_split_uses(m, arr, len_vars, ints, max_k, mask)
        }
        T::Ret(v) => *v != arr && !len_vars.contains(v),
        T::Ret2(a, b) => *a != arr && *b != arr && !len_vars.contains(a) && !len_vars.contains(b),
        T::Tail(Rhs::Block(bt)) => analyze_split_uses(bt, arr, len_vars, ints, max_k, mask),
        T::Tail(other) => !check_rhs_escape(other),
        T::Jump(_) | T::Fail => true,
    }
}

fn specialize_split_mask(t: T, split_ext: usize, nvars: &mut V) -> T {
    match t {
        T::Let(v, Rhs::Prim(Op::Ext(i), a), b) if i == split_ext => {
            let mut len_vars = HashSet::new();
            let mut ints = HashMap::new();
            let mut max_k = -1i64;
            let mut mask = 0u64;
            if analyze_split_uses(&b, v, &mut len_vars, &mut ints, &mut max_k, &mut mask) && max_k >= 0 {
                *nvars += 2;
                let (lim_v, mask_v) = (*nvars - 1, *nvars);
                let b2 = specialize_split_mask(*b, split_ext, nvars);
                return T::Let(
                    lim_v,
                    Rhs::Imm(imm(max_k + 1)),
                    bx(T::Let(
                        mask_v,
                        Rhs::Imm(imm(mask as i64)),
                        bx(T::Let(v, Rhs::Prim(Op::SplitMask, vec![a[0], a[1], lim_v, mask_v]), bx(b2))),
                    )),
                );
            }
            T::Let(v, Rhs::Prim(Op::Ext(i), a), bx(specialize_split_mask(*b, split_ext, nvars)))
        }
        other => map_children(other, &mut |sub| specialize_split_mask(sub, split_ext, nvars)),
    }
}

