//! Post-RC cold-branch outlining: moves heavy non-recursive error/rebalance arms
//! (such as RBTree/Map rotation clauses) out into separate `$cold` functions so the
//! hot path stays compact and register-resident.
use crate::lower::{bx, Func, Jn, Program, Rhs, T, V};
use crate::rc::Rc;
use std::collections::{BTreeSet, HashMap, HashSet};

const MIN_FUNC_NODES: usize = 80;
const MIN_ARM_NODES: usize = 12;
const MAX_OUTLINE_ARGS: usize = 12;

pub fn run(prog: &mut Program, rc: &mut Rc) {
    let orig_len = prog.funcs.len();
    let mut new_funcs = Vec::new();
    for i in 0..orig_len {
        if rc.can_throw[i] || node_count(&prog.funcs[i].body) <= MIN_FUNC_NODES {
            continue;
        }
        let fname = prog.funcs[i].name.clone();
        let ret_raw = rc.ret_raw[i];
        let ret_num = rc.ret_num[i];
        let mut count = 0usize;
        let mut body = std::mem::replace(&mut prog.funcs[i].body, T::Fail);
        body = outline_tail(
            body,
            i,
            &fname,
            ret_raw,
            ret_num,
            0,
            false,
            orig_len,
            &mut count,
            &mut new_funcs,
            rc,
        );
        prog.funcs[i].body = body;
    }
    prog.funcs.extend(new_funcs);
}

#[allow(clippy::too_many_arguments)]
fn outline_tail(
    t: T,
    func_idx: usize,
    fname: &str,
    ret_raw: bool,
    ret_num: bool,
    depth: usize,
    in_join_body: bool,
    orig_len: usize,
    count: &mut usize,
    new_funcs: &mut Vec<Func>,
    rc: &mut Rc,
) -> T {
    if (depth >= 2 || in_join_body)
        && !matches!(t, T::If(..) | T::IsCtor(..) | T::Join(..))
        && !contains_self_call(&t, func_idx)
        && !has_free_jumps(&t)
        && is_heavy_arm(&t)
    {
        let fvs: Vec<V> = free_vars(&t).into_iter().collect();
        if fvs.len() <= MAX_OUTLINE_ARGS {
            let g = orig_len + new_funcs.len();
            let cold_name = format!("{fname}$cold{}", *count);
            *count += 1;
            new_funcs.push(Func {
                name: cold_name,
                params: fvs.clone(),
                body: t,
                closure: false,
            });
            rc.ret_raw.push(ret_raw);
            rc.ret_num.push(ret_num);
            rc.can_throw.push(false);
            rc.cleanups.push(HashMap::new());
            return T::Tail(Rhs::Call(g, fvs));
        }
    }

    match t {
        T::Let(v, r, b) => T::Let(
            v,
            r,
            bx(outline_tail(
                *b,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        T::Dup(v, b) => T::Dup(
            v,
            bx(outline_tail(
                *b,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        T::Drop(v, b) => T::Drop(
            v,
            bx(outline_tail(
                *b,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        T::Cell(x, tag, nf, b) => T::Cell(
            x,
            tag,
            nf,
            bx(outline_tail(
                *b,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        T::If(c, a, b) => T::If(
            c,
            bx(outline_tail(
                *a,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth + 1,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
            bx(outline_tail(
                *b,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth + 1,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(
            x,
            tag,
            nf,
            sole,
            bx(outline_tail(
                *a,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth + 1,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
            bx(outline_tail(
                *b,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth + 1,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        T::Join(j, jb, m) => T::Join(
            j,
            bx(outline_tail(
                *jb,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth,
                true,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
            bx(outline_tail(
                *m,
                func_idx,
                fname,
                ret_raw,
                ret_num,
                depth,
                in_join_body,
                orig_len,
                count,
                new_funcs,
                rc,
            )),
        ),
        other => other,
    }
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

fn contains_self_call(t: &T, func_idx: usize) -> bool {
    match t {
        T::Let(_, r, b) => rhs_has_self(r, func_idx) || contains_self_call(b, func_idx),
        T::Tail(r) => rhs_has_self(r, func_idx),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => contains_self_call(b, func_idx),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            contains_self_call(a, func_idx) || contains_self_call(b, func_idx)
        }
        T::Ret(_) | T::Jump(_) | T::Fail => false,
    }
}

fn rhs_has_self(r: &Rhs, func_idx: usize) -> bool {
    match r {
        Rhs::Call(g, _) => *g == func_idx,
        Rhs::Block(t) => contains_self_call(t, func_idx),
        _ => false,
    }
}

fn has_free_jumps(t: &T) -> bool {
    fn check(t: &T, defined: &mut HashSet<Jn>) -> bool {
        match t {
            T::Jump(j) => !defined.contains(j),
            T::Join(j, jb, m) => {
                defined.insert(*j);
                let res = check(jb, defined) || check(m, defined);
                defined.remove(j);
                res
            }
            T::Let(_, Rhs::Block(bt), b) => check(bt, defined) || check(b, defined),
            T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => check(b, defined),
            T::Tail(Rhs::Block(bt)) => check(bt, defined),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) => check(a, defined) || check(b, defined),
            T::Tail(_) | T::Ret(_) | T::Fail => false,
        }
    }
    check(t, &mut HashSet::new())
}

fn is_heavy_arm(t: &T) -> bool {
    fn count_nodes(t: &T) -> usize {
        match t {
            T::Let(_, r, b) => 1 + rhs_nodes(r) + count_nodes(b),
            T::Tail(r) => 1 + rhs_nodes(r),
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => 1 + count_nodes(b),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => 1 + count_nodes(a) + count_nodes(b),
            T::Ret(_) | T::Jump(_) | T::Fail => 1,
        }
    }
    fn all_paths_heavy(t: &T, saw_drop_spec: bool, allocs: usize, joins_heavy: &mut HashMap<Jn, bool>) -> bool {
        match t {
            T::Let(_, Rhs::DropSpec { .. }, b) => all_paths_heavy(b, true, allocs, joins_heavy),
            T::Let(_, Rhs::Alloc(..) | Rhs::AllocAt(..), b) => {
                all_paths_heavy(b, saw_drop_spec, allocs + 1, joins_heavy)
            }
            T::Let(_, Rhs::Block(_), b) => {
                all_paths_heavy(b, saw_drop_spec, allocs, joins_heavy)
            }
            T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => {
                all_paths_heavy(b, saw_drop_spec, allocs, joins_heavy)
            }
            T::Tail(Rhs::Alloc(..) | Rhs::AllocAt(..)) => saw_drop_spec || allocs + 1 >= 2,
            T::Tail(_) | T::Ret(_) => saw_drop_spec || allocs >= 2,
            T::Fail => true,
            T::Jump(j) => saw_drop_spec || allocs >= 2 || joins_heavy.get(j).copied().unwrap_or(false),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) => {
                all_paths_heavy(a, saw_drop_spec, allocs, joins_heavy)
                    && all_paths_heavy(b, saw_drop_spec, allocs, joins_heavy)
            }
            T::Join(j, jb, m) => {
                let jh = all_paths_heavy(jb, saw_drop_spec, allocs, joins_heavy);
                joins_heavy.insert(*j, jh);
                all_paths_heavy(m, saw_drop_spec, allocs, joins_heavy)
            }
        }
    }
    count_nodes(t) >= MIN_ARM_NODES && all_paths_heavy(t, false, 0, &mut HashMap::new())
}

fn free_vars(t: &T) -> BTreeSet<V> {
    let mut s = BTreeSet::new();
    match t {
        T::Let(v, r, b) => {
            s.extend(free_vars(b));
            s.remove(v);
            s.extend(free_rhs_vars(r));
        }
        T::Dup(v, b) | T::Drop(v, b) => {
            s.extend(free_vars(b));
            s.insert(*v);
        }
        T::Cell(_, _, _, b) => s.extend(free_vars(b)),
        T::Ret(v) => {
            s.insert(*v);
        }
        T::Tail(r) => s.extend(free_rhs_vars(r)),
        T::If(c, a, b) | T::IsCtor(c, _, _, _, a, b) => {
            s.extend(free_vars(a));
            s.extend(free_vars(b));
            s.insert(*c);
        }
        T::Join(_, jb, m) => {
            s.extend(free_vars(jb));
            s.extend(free_vars(m));
        }
        T::Jump(_) | T::Fail => {}
    }
    s
}

fn free_rhs_vars(r: &Rhs) -> BTreeSet<V> {
    let mut s = BTreeSet::new();
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) => {}
        Rhs::Prim(_, a) | Rhs::Call(_, a) | Rhs::Clo(_, a) | Rhs::Alloc(_, a) => s.extend(a.iter().copied()),
        Rhs::Apply(f, x) => {
            s.insert(*f);
            s.insert(*x);
        }
        Rhs::AllocAt(tok, _, a) => {
            s.insert(*tok);
            s.extend(a.iter().copied());
        }
        Rhs::Field(x, _, _)
        | Rhs::Select(x, _)
        | Rhs::Copy(x)
        | Rhs::FreeToken(x)
        | Rhs::Print(x)
        | Rhs::SetGlobal(_, x) => {
            s.insert(*x);
        }
        Rhs::Set(r, _, v) => {
            s.insert(*r);
            s.insert(*v);
        }
        Rhs::DropSpec { x, kept, .. } => {
            s.insert(*x);
            s.extend(kept.iter().map(|(v, _)| *v));
        }
        Rhs::Block(t) => s.extend(free_vars(t)),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repr::Repr;

    fn make_prog_and_rc(funcs: Vec<Func>, can_throw: Vec<bool>) -> (Program, Rc) {
        let repr = Repr {
            ret_raw: vec![false; funcs.len()],
            ret_num: vec![false; funcs.len()],
            ..Repr::default()
        };
        let mut rc = Rc::new(100, repr, &funcs);
        rc.can_throw = can_throw;
        let prog = Program {
            funcs,
            statics: vec![],
            ncafs: 0,
            nvars: 100,
            missing: BTreeSet::new(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
        };
        (prog, rc)
    }

    fn heavy_arm(cell: V, kept_v: V, extra: V) -> T {
        let mut t = T::Tail(Rhs::AllocAt(20, 1, vec![kept_v, extra, 21, 22]));
        for k in 0..8u32 {
            t = T::Let(30 + k, Rhs::Imm(1), bx(t));
        }
        t = T::Let(22, Rhs::Field(cell, 1, Some((1, 4))), bx(t));
        t = T::Let(21, Rhs::Field(cell, 0, Some((1, 4))), bx(t));
        T::Let(
            20,
            Rhs::DropSpec { x: cell, nf: 4, kept: vec![(kept_v, 1)], reuse: true, mask: 5 },
            bx(t),
        )
    }

    fn pad_lets(n: u32, tail: T) -> T {
        let mut t = tail;
        for k in 0..n {
            t = T::Let(60 + k, Rhs::Imm(1), bx(t));
        }
        t
    }

    #[test]
    fn outlines_heavy_nested_arm_and_extends_rc() {
        let heavy = heavy_arm(2, 3, 4);
        let light = T::Tail(Rhs::Alloc(1, vec![3, 4]));
        // depth >= 2 at heavy: If(1, If(2, heavy, light), light) wrapped in enough lets to exceed MIN_FUNC_NODES
        let inner = T::If(2, bx(heavy), bx(light.clone()));
        let body = pad_lets(70, T::If(1, bx(inner), bx(light)));
        let funcs = vec![Func { name: "f".into(), params: vec![1, 2, 3, 4], body, closure: false }];
        let (mut prog, mut rc) = make_prog_and_rc(funcs, vec![false]);

        run(&mut prog, &mut rc);

        assert_eq!(prog.funcs.len(), 2, "expected one $cold function");
        assert_eq!(prog.funcs[1].name, "f$cold0");
        assert_eq!(prog.funcs[1].params, vec![2, 3, 4]);
        assert_eq!(rc.ret_raw.len(), 2);
        assert_eq!(rc.ret_num.len(), 2);
        assert_eq!(rc.can_throw.len(), 2);
        assert_eq!(rc.cleanups.len(), 2);
        assert!(!rc.can_throw[1]);
    }

    #[test]
    fn mixed_if_is_not_outlined_whole() {
        let heavy = heavy_arm(2, 3, 4);
        let light = T::Tail(Rhs::Alloc(1, vec![3, 4]));
        let mixed = T::Let(10, Rhs::Imm(1), bx(T::If(2, bx(heavy), bx(light.clone()))));
        let body = pad_lets(70, T::If(1, bx(T::If(1, bx(mixed), bx(light.clone()))), bx(light)));
        let funcs = vec![Func { name: "f".into(), params: vec![1, 2, 3, 4], body, closure: false }];
        let (mut prog, mut rc) = make_prog_and_rc(funcs, vec![false]);

        run(&mut prog, &mut rc);

        assert_eq!(prog.funcs.len(), 2);
        // Outlined arm starts with DropSpec, not the outer mixed If.
        assert!(matches!(prog.funcs[1].body, T::Let(20, Rhs::DropSpec { .. }, _)));
    }

    #[test]
    fn skips_throwing_function() {
        let heavy = heavy_arm(2, 3, 4);
        let light = T::Tail(Rhs::Alloc(1, vec![3, 4]));
        let body = pad_lets(70, T::If(1, bx(T::If(2, bx(heavy), bx(light.clone()))), bx(light)));
        let funcs = vec![Func { name: "f".into(), params: vec![1, 2, 3, 4], body, closure: false }];
        let (mut prog, mut rc) = make_prog_and_rc(funcs, vec![true]);

        run(&mut prog, &mut rc);

        assert_eq!(prog.funcs.len(), 1);
    }
}
