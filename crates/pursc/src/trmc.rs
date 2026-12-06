//! Tail recursion modulo constructor, after reference counting. A function whose non-tail self calls all feed
//! the same field of a constructor it then returns (`Cons (f x) (go xs)`), gets a
//! destination-passing copy `f$dps(params.., dst)`: each such site allocates the cell with an immediate in the
//! hole, fills the hole of `dst` with it and loops on the new cell; every other result fills the hole of `dst`.
//! `f` itself allocates the first cell and calls the copy once, so the recursion runs in constant stack. When an
//! exception unwinds out of the copy, `f`'s frame owns the first cell and releases the chain built so far, whose
//! open hole holds an immediate.
use crate::ir::{bx, Func, Op, Program, Rhs, T, V, UNIT};
use crate::rc::{Owned, Rc};
use std::collections::{HashMap, HashSet};

/// A self call `Let(r, Call(f, args), k)` whose continuation `k` is drops of variables the call does not take,
/// then the return of a constructor with `r` in field `slot` and nowhere else.
struct Site {
    slot: usize,
}

pub fn run(prog: &mut Program, rc: &mut Rc) {
    let n = prog.funcs.len();
    for i in 0..n {
        if prog.funcs[i].ret2 || rc.ret_raw[i] || rc.ret_num[i] { continue }
        let scalar = |v: V| rc.scalar.contains(&v) || rc.raw.contains(&v);
        let Some(slot) = slot_of(&prog.funcs[i].body, i, &scalar) else { continue };
        let g = prog.funcs.len();
        let mut nv = rc.fresh();
        let dst = nv;
        let dps_body = dps(prog.funcs[i].body.clone(), i, g, dst, slot, &mut nv);
        let mut cleanups = rc.cleanups[i].clone();
        let entry = entry(std::mem::replace(&mut prog.funcs[i].body, T::Fail), i, g, &mut nv, &mut cleanups);
        while rc.fresh() < nv {}
        prog.funcs[i].body = entry;
        let mut params = prog.funcs[i].params.clone();
        params.push(dst);
        prog.funcs.push(Func { name: format!("{}$dps", prog.funcs[i].name), params, body: dps_body, closure: false, ret2: false });
        rc.ret_raw.push(false);
        rc.ret_num.push(false);
        rc.ret2.push(false);
        rc.ret2_raw.push([false, false]);
        let throws = rc.can_throw[i];
        rc.can_throw.push(throws);
        rc.cleanups.push(rc.cleanups[i].clone());
        rc.cleanups[i] = cleanups;
    }
}

/// The field every self call of `f` feeds, when all of them are constructor sites and there is at least one.
fn slot_of(body: &T, f: usize, scalar: &dyn Fn(V) -> bool) -> Option<usize> {
    let mut slots = HashSet::new();
    if !scan(body, f, scalar, &mut slots) || slots.len() != 1 { return None }
    slots.into_iter().next()
}

fn scan(t: &T, f: usize, scalar: &dyn Fn(V) -> bool, slots: &mut HashSet<usize>) -> bool {
    match t {
        T::Let(r, Rhs::Call(g, args), k) if *g == f => match site(*r, args, k, scalar) {
            Some(s) => { slots.insert(s.slot); true }
            None => false,
        },
        T::Let(_, Rhs::Block(b), k) => !calls(b, f) && scan(k, f, scalar, slots),
        T::Let(_, _, k) | T::Let2(_, _, _, _, k) | T::Dup(_, k) | T::Drop(_, k) | T::Cell(_, _, _, k) => scan(k, f, scalar, slots),
        T::Tail(Rhs::Block(b)) => !calls(b, f),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => scan(a, f, scalar, slots) && scan(b, f, scalar, slots),
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => true,
    }
}

/// Drops of the call's arguments are allowed only for scalars, whose drop does nothing: the site moves its drops
/// before the call.
fn site(r: V, args: &[V], mut k: &T, scalar: &dyn Fn(V) -> bool) -> Option<Site> {
    loop {
        match k {
            T::Drop(v, b) if *v != r && (!args.contains(v) || scalar(*v)) => k = b,
            T::Tail(Rhs::Alloc(_, fs) | Rhs::AllocAt(_, _, fs)) => {
                let at: Vec<usize> = fs.iter().enumerate().filter(|(_, v)| **v == r).map(|(i, _)| i).collect();
                return (at.len() == 1).then(|| Site { slot: at[0] });
            }
            _ => return None,
        }
    }
}

fn calls(t: &T, f: usize) -> bool {
    let r = |x: &Rhs| match x { Rhs::Call(g, _) => *g == f, Rhs::Block(b) => calls(b, f), _ => false };
    match t {
        T::Let(_, x, b) => r(x) || calls(b, f),
        T::Let2(_, _, g, _, b) => *g == f || calls(b, f),
        T::Tail(x) => r(x),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => calls(b, f),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => calls(a, f) || calls(b, f),
        T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => false,
    }
}

fn fresh(nv: &mut V) -> V { *nv += 1; *nv }

/// The cell of a site with an immediate in the hole, bound to `c`, after the site's drops.
fn hole_cell(r: V, k: T, c: V, nv: &mut V, then: impl FnOnce(V) -> T) -> T {
    match k {
        T::Drop(v, b) => T::Drop(v, bx(hole_cell(r, *b, c, nv, then))),
        T::Tail(a) => {
            let z = fresh(nv);
            let a = match a {
                Rhs::Alloc(tag, fs) => Rhs::Alloc(tag, fs.into_iter().map(|v| if v == r { z } else { v }).collect()),
                Rhs::AllocAt(t, tag, fs) => Rhs::AllocAt(t, tag, fs.into_iter().map(|v| if v == r { z } else { v }).collect()),
                _ => unreachable!(),
            };
            T::Let(z, Rhs::Imm(UNIT), bx(T::Let(c, a, bx(then(c)))))
        }
        _ => unreachable!(),
    }
}

/// `f`'s own body: each site allocates its cell, lets `f$dps` fill the hole, and returns the cell. Across the
/// new call the frame owns what it owned across the old one, less what the cell and the drops took, plus the cell.
fn entry(t: T, f: usize, g: usize, nv: &mut V, cleanups: &mut HashMap<V, Vec<Owned>>) -> T {
    match t {
        T::Let(r, Rhs::Call(h, args), k) if h == f => {
            let c = fresh(nv);
            let u = fresh(nv);
            if let Some(mut o) = cleanups.remove(&r) {
                let taken = taken(&k);
                o.retain(|x| !matches!(x, Owned::Ref(v) | Owned::Token(v) if taken.contains(v)));
                o.push(Owned::Ref(c));
                o.sort();
                cleanups.insert(u, o);
            }
            hole_cell(r, *k, c, nv, |c| {
                let mut a = args.clone();
                a.push(c);
                T::Let(u, Rhs::Call(g, a), bx(T::Ret(c)))
            })
        }
        other => map_tails(other, &mut |t, nv| entry(t, f, g, nv, cleanups), nv),
    }
}

/// The variables a site's continuation releases or moves into its cell.
fn taken(mut k: &T) -> HashSet<V> {
    let mut out = HashSet::new();
    loop {
        match k {
            T::Drop(v, b) => { out.insert(*v); k = b }
            T::Tail(Rhs::Alloc(_, fs)) => { out.extend(fs); return out }
            T::Tail(Rhs::AllocAt(t, _, fs)) => { out.insert(*t); out.extend(fs); return out }
            _ => return out,
        }
    }
}

/// `f$dps`'s body: results fill the hole of `dst`, sites fill it with their cell and loop on that cell.
fn dps(t: T, f: usize, g: usize, dst: V, slot: usize, nv: &mut V) -> T {
    match t {
        T::Let(r, Rhs::Call(h, args), k) if h == f => {
            let c = fresh(nv);
            let u = fresh(nv);
            hole_cell(r, *k, c, nv, |c| {
                let mut a = args.clone();
                a.push(c);
                T::Let(u, Rhs::Prim(Op::Fill(slot as u16), vec![dst, c]), bx(T::Tail(Rhs::Call(g, a))))
            })
        }
        T::Tail(Rhs::Call(h, mut args)) if h == f => { args.push(dst); T::Tail(Rhs::Call(g, args)) }
        T::Tail(Rhs::Block(b)) => {
            let v = fresh(nv);
            fill(T::Let(v, Rhs::Block(b), bx(T::Ret(v))), dst, slot, nv)
        }
        T::Tail(r) => {
            let v = fresh(nv);
            fill(T::Let(v, r, bx(T::Ret(v))), dst, slot, nv)
        }
        T::Ret(v) => fill(T::Ret(v), dst, slot, nv),
        other => map_tails(other, &mut |t, nv| dps(t, f, g, dst, slot, nv), nv),
    }
}

/// Replaces the final `Ret(v)` of a straight line with filling the hole of `dst` with `v` and returning unit.
fn fill(t: T, dst: V, slot: usize, nv: &mut V) -> T {
    match t {
        T::Let(v, r, b) => T::Let(v, r, bx(fill(*b, dst, slot, nv))),
        T::Ret(v) => {
            let (u, w) = (fresh(nv), fresh(nv));
            T::Let(u, Rhs::Prim(Op::Fill(slot as u16), vec![dst, v]), bx(T::Let(w, Rhs::Imm(UNIT), bx(T::Ret(w)))))
        }
        _ => unreachable!(),
    }
}

/// Applies `go` to every function-level tail position of `t`, leaving blocks' insides alone.
fn map_tails(t: T, go: &mut dyn FnMut(T, &mut V) -> T, nv: &mut V) -> T {
    match t {
        T::Let(v, r, b) => T::Let(v, r, bx(go(*b, nv))),
        T::Let2(v0, v1, f, a, b) => T::Let2(v0, v1, f, a, bx(go(*b, nv))),
        T::Dup(v, b) => T::Dup(v, bx(go(*b, nv))),
        T::Drop(v, b) => T::Drop(v, bx(go(*b, nv))),
        T::Cell(x, tag, n, b) => T::Cell(x, tag, n, bx(go(*b, nv))),
        T::If(c, a, b) => { let a = go(*a, nv); T::If(c, bx(a), bx(go(*b, nv))) }
        T::IsCtor(x, tag, n, s, a, b) => { let a = go(*a, nv); T::IsCtor(x, tag, n, s, bx(a), bx(go(*b, nv))) }
        T::Join(j, jb, m) => { let jb = go(*jb, nv); T::Join(j, bx(jb), bx(go(*m, nv))) }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => t,
    }
}
