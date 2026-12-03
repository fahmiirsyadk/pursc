//! `runPar` from Aff.js, behind `parallel`, `sequential`, `race` and `parTraverse`, and the supervisor that owns the fibers
//! forked by `supervise`. The applicative tree is built in heap cells that are mutated in place, as in Aff.js, and each
//! branch is an aff.rs fiber. `NUL` is Aff.js's `null`, and `EMPTY` is its unresolved slot.
use super::{
    apply, at, clo, exit_uncaught, fiber_run, kill, left, node, on_complete, put, right, run_eff, spawn, tagof, Fib,
    Own, ASYNC, CONS, CONTINUE, ERR, LEFT, PARALT, PARAPPLY, PARMAP, PURE, RETURN, SEQ, SUPERVISOR, SYNC,
};
use crate::effect::cap;
use crate::registry::label;
use crate::string::new_str;
use crate::{imm, rt_alloc, BOX, FORKED, REC, UNIT};
use std::time::Duration;

const NUL: u64 = UNIT;
const EMPTY: u64 = imm(2);
const FIBER_L: u64 = label::FIBER;
const SUPERVISOR_L: u64 = label::SUPERVISOR;

const ROOT: usize = 0;
const FID: usize = 1;
const FIBERS: usize = 2;
const KID: usize = 3;
const KILLS: usize = 4;
const INTR: usize = 5;
const CB: usize = 6;
const SUP: usize = 7;

unsafe fn raw(c: u64, i: usize) -> u64 { *(c as *const u64).add(1 + i) }

unsafe fn num(c: u64, i: usize) -> i64 { (raw(c, i) as i64) >> 1 }

unsafe fn set_num(c: u64, i: usize, n: i64) { put(c, i, Own::int(n)) }

fn nul() -> Own { Own(NUL) }

unsafe fn cons(h: Own, t: Own) -> Own { node(CONS, [h, t]) }

/// An association list in key order: each entry is a pair of the key and its value.
unsafe fn al_add(l: Own, k: i64, v: Own) -> Own {
    if l.raw() == NUL { return cons(node(CONS, [Own::int(k), v]), nul()) }
    let (e, rest) = (at(l.raw(), 0), at(l.raw(), 1));
    cons(e, al_add(rest, k, v))
}

unsafe fn al_del(l: Own, k: i64) -> Own {
    if l.raw() == NUL { return l }
    let (e, rest) = (at(l.raw(), 0), at(l.raw(), 1));
    if num(e.raw(), 0) == k { al_del(rest, k) } else { cons(e, al_del(rest, k)) }
}

unsafe fn al_find(mut l: u64, k: i64) -> Option<Own> {
    while l != NUL {
        let e = raw(l, 0);
        if num(e, 0) == k { return Some(at(e, 1)) }
        l = raw(l, 1);
    }
    None
}

unsafe fn push(head: &mut Own, tail: &mut Own) {
    if head.raw() != NUL { *tail = cons(std::mem::replace(head, nul()), std::mem::replace(tail, nul())) }
}

unsafe fn is_left(v: u64) -> bool { v & 1 == 0 && tagof(v) == LEFT }

unsafe fn early() -> Own { node(ERR, [Own(new_str(&[&b"[ParAff] Early exit"[..]]))]) }

unsafe fn kill_walk(s: u64, error: Own, par: Own, cb: Own) -> Own {
    let count = node(BOX, [Own::int(0)]);
    let mut kills: Vec<Own> = vec![];
    let (mut step, mut head, mut tail) = (par, nul(), nul());
    loop {
        match tagof(step.raw()) {
            FORKED => {
                if raw(step.raw(), 2) == EMPTY {
                    let fib = al_find(raw(s, FIBERS), num(step.raw(), 0)).expect("pursc: forked fiber");
                    set_num(count.raw(), 0, num(count.raw(), 0) + 1);
                    let kcb = clo(kill_count_k, &[count.raw(), cb.raw()]);
                    kills.push(kill(&Fib(fib), error.clone(), kcb));
                }
                if head.raw() == NUL { break }
                step = at(head.raw(), 1);
                if tail.raw() == NUL {
                    head = nul()
                } else {
                    let t = std::mem::replace(&mut tail, nul());
                    head = at(t.raw(), 0);
                    tail = at(t.raw(), 1);
                }
            }
            PARMAP => step = at(step.raw(), 1),
            PARAPPLY | PARALT => {
                push(&mut head, &mut tail);
                let n = std::mem::replace(&mut step, nul());
                step = at(n.raw(), 0);
                head = n;
            }
            _ => unreachable!(),
        }
    }
    if num(count.raw(), 0) == 0 {
        run_eff(apply(cb, right(Own(UNIT))));
    } else {
        for kid in 0..kills.len() {
            let e = std::mem::replace(&mut kills[kid], nul());
            kills[kid] = run_eff(e);
        }
    }
    kills.into_iter().rev().fold(nul(), |t, k| cons(k, t))
}

extern "C-unwind" fn kill_count_k(c: u64, result: u64) -> u64 {
    unsafe {
        let r = Own(result);
        clo(kill_count_eff, &[cap(c, 0), cap(c, 1), r.raw()]).into_raw()
    }
}

extern "C-unwind" fn kill_count_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let n = num(cap(c, 0), 0) - 1;
        set_num(cap(c, 0), 0, n);
        if n == 0 { run_eff(apply(Own::share(cap(c, 1)), Own::share(cap(c, 2)))); }
        UNIT
    }
}

unsafe fn cancel_side(s: u64, value: Own, tail: &Own, other: u64) -> bool {
    let kid = num(s, KID);
    set_num(s, KID, kid + 1);
    let flag = node(BOX, [Own::int(1)]);
    let k = clo(join_cont_k, &[s, imm(kid), flag.raw(), value.raw(), tail.raw()]);
    let table = kill_walk(s, early(), Own::share(other), k);
    put(s, KILLS, al_add(at(s, KILLS), kid, table));
    if num(flag.raw(), 0) == 1 {
        set_num(flag.raw(), 0, 0);
        return true;
    }
    false
}

extern "C-unwind" fn join_cont_k(c: u64, unit: u64) -> u64 {
    unsafe {
        drop(Own(unit));
        clo(join_cont_eff, &[cap(c, 0), cap(c, 1), cap(c, 2), cap(c, 3), cap(c, 4)]).into_raw()
    }
}

extern "C-unwind" fn join_cont_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let (s, kid, flag, tail) = (cap(c, 0), (cap(c, 1) as i64) >> 1, cap(c, 2), cap(c, 4));
        let value = Own::share(cap(c, 3));
        put(s, KILLS, al_del(at(s, KILLS), kid));
        if num(flag, 0) == 1 {
            set_num(flag, 0, 0)
        } else if tail == NUL {
            join(s, value, nul(), nul())
        } else {
            join(s, value, at(tail, 0), at(tail, 1))
        }
        UNIT
    }
}

unsafe fn join(s: u64, result: Own, head: Own, tail: Own) {
    let (mut fail, mut step) = if tagof(result.raw()) == LEFT { (result, nul()) } else { (nul(), result) };
    let (mut head, mut tail) = (head, tail);
    loop {
        if raw(s, INTR) != NUL { return }
        if head.raw() == NUL {
            let v = if fail.raw() != NUL { fail } else { step };
            run_eff(apply(at(s, CB), v));
            return;
        }
        let h = head.raw();
        if raw(h, 2) != EMPTY { return }
        match tagof(h) {
            PARMAP => {
                if fail.raw() == NUL {
                    let v = right(apply(at(h, 0), at(step.raw(), 0)));
                    put(h, 2, v.clone());
                    step = v;
                } else {
                    put(h, 2, fail.clone());
                }
            }
            PARAPPLY => {
                let (lhs, rhs) = (raw(raw(h, 0), 2), raw(raw(h, 1), 2));
                if fail.raw() != NUL {
                    put(h, 2, fail.clone());
                    let other = if fail.raw() == lhs { raw(h, 1) } else { raw(h, 0) };
                    if cancel_side(s, fail.clone(), &tail, other) { return }
                } else if lhs == EMPTY || rhs == EMPTY {
                    return;
                } else {
                    step = right(apply(at(lhs, 0), at(rhs, 0)));
                    put(h, 2, step.clone());
                }
            }
            _ => {
                let (lhs, rhs) = (raw(raw(h, 0), 2), raw(raw(h, 1), 2));
                if (lhs == EMPTY && is_left(rhs)) || (rhs == EMPTY && is_left(lhs)) { return }
                if lhs != EMPTY && is_left(lhs) && rhs != EMPTY && is_left(rhs) {
                    let f = if step.raw() == lhs { rhs } else { lhs };
                    fail = Own::share(f);
                    step = nul();
                    put(h, 2, Own::share(f));
                } else {
                    put(h, 2, step.clone());
                    let other = if step.raw() == lhs { raw(h, 1) } else { raw(h, 0) };
                    if cancel_side(s, step.clone(), &tail, other) { return }
                }
            }
        }
        if tail.raw() == NUL {
            head = nul()
        } else {
            let t = std::mem::replace(&mut tail, nul());
            head = at(t.raw(), 0);
            tail = at(t.raw(), 1);
        }
    }
}

extern "C-unwind" fn resolve_k(c: u64, result: u64) -> u64 {
    unsafe {
        let r = Own(result);
        clo(resolve_eff, &[cap(c, 0), cap(c, 1), r.raw()]).into_raw()
    }
}

extern "C-unwind" fn resolve_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let (s, forked) = (cap(c, 0), cap(c, 1));
        let result = Own::share(cap(c, 2));
        put(s, FIBERS, al_del(at(s, FIBERS), num(forked, 0)));
        put(forked, 2, result.clone());
        let stack = at(forked, 1);
        put(forked, 1, nul());
        join(s, result, at(stack.raw(), 0), at(stack.raw(), 1));
        UNIT
    }
}

unsafe fn build(s: u64, par: Own) {
    let (mut status, mut step, mut head, mut tail) = (CONTINUE, par, nul(), nul());
    loop {
        match status {
            CONTINUE => match tagof(step.raw()) {
                PARMAP => {
                    push(&mut head, &mut tail);
                    head = node(PARMAP, [at(step.raw(), 0), Own(EMPTY), Own(EMPTY)]);
                    step = at(step.raw(), 1);
                }
                t @ (PARAPPLY | PARALT) => {
                    push(&mut head, &mut tail);
                    head = node(t, [Own(EMPTY), at(step.raw(), 1), Own(EMPTY)]);
                    step = at(step.raw(), 0);
                }
                _ => {
                    let fid = num(s, FID);
                    set_num(s, FID, fid + 1);
                    status = RETURN;
                    let fork = node(FORKED, [Own::int(fid), cons(head.clone(), tail.clone()), Own(EMPTY)]);
                    let fib = Fib::new(std::mem::replace(&mut step, nul()), at(s, SUP));
                    drop(on_complete(&fib, false, clo(resolve_k, &[s, fork.raw()])));
                    put(s, FIBERS, al_add(at(s, FIBERS), fid, fib.0.clone()));
                    let sup = at(s, SUP);
                    if sup.raw() != NUL { register(&sup, &fib) }
                    step = fork;
                }
            },
            RETURN => {
                if head.raw() == NUL { break }
                if raw(head.raw(), 0) == EMPTY {
                    put(head.raw(), 0, step);
                    step = at(head.raw(), 1);
                    put(head.raw(), 1, Own(EMPTY));
                    status = CONTINUE;
                } else {
                    put(head.raw(), 1, step);
                    step = std::mem::replace(&mut head, nul());
                    if tail.raw() == NUL {
                        head = nul()
                    } else {
                        let t = std::mem::replace(&mut tail, nul());
                        head = at(t.raw(), 0);
                        tail = at(t.raw(), 1);
                    }
                }
            }
            _ => unreachable!(),
        }
    }
    put(s, ROOT, step);
}

unsafe fn run_par(sup: Own, par: Own, cb: Own) -> Own {
    let s = node(BOX, [nul(), Own::int(0), nul(), Own::int(0), nul(), nul(), cb, sup]);
    build(s.raw(), par);
    let fibers = at(s.raw(), FIBERS);
    let mut l = fibers.raw();
    while l != NUL {
        fiber_run(&Fib(at(raw(l, 0), 1)));
        l = raw(l, 1);
    }
    clo(canceler_k, &[s.raw()])
}

extern "C-unwind" fn canceler_k(c: u64, kill_error: u64) -> u64 {
    unsafe {
        let e = Own(kill_error);
        node(ASYNC, [clo(canceler_f, &[cap(c, 0), e.raw()])]).into_raw()
    }
}

extern "C-unwind" fn canceler_f(c: u64, kill_cb: u64) -> u64 {
    unsafe {
        let k = Own(kill_cb);
        clo(canceler_eff, &[cap(c, 0), cap(c, 1), k.raw()]).into_raw()
    }
}

extern "C-unwind" fn canceler_eff(c: u64, _: u64) -> u64 {
    unsafe { cancel(cap(c, 0), Own::share(cap(c, 1)), Own::share(cap(c, 2))).into_raw() }
}

unsafe fn cancel(s: u64, error: Own, cb: Own) -> Own {
    put(s, INTR, left(error.clone()));
    let kills = at(s, KILLS);
    let mut l = kills.raw();
    while l != NUL {
        let mut t = raw(raw(l, 0), 1);
        while t != NUL {
            run_eff(at(t, 0));
            t = raw(t, 1);
        }
        l = raw(l, 1);
    }
    put(s, KILLS, nul());
    let table = kill_walk(s, error, at(s, ROOT), cb);
    Own(clo(cancel_k, &[table.raw()]).into_raw())
}

extern "C-unwind" fn cancel_k(c: u64, err: u64) -> u64 {
    unsafe {
        drop(Own(err));
        node(ASYNC, [clo(cancel_f, &[cap(c, 0)])]).into_raw()
    }
}

extern "C-unwind" fn cancel_f(c: u64, _: u64) -> u64 {
    unsafe { clo(cancel_eff, &[cap(c, 0)]).into_raw() }
}

extern "C-unwind" fn cancel_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let mut t = cap(c, 0);
        while t != NUL {
            run_eff(at(t, 0));
            t = raw(t, 1);
        }
        clo(non_canceler, &[]).into_raw()
    }
}

extern "C-unwind" fn non_canceler(_: u64, err: u64) -> u64 {
    unsafe {
        drop(Own(err));
        node(PURE, [Own(UNIT)]).into_raw()
    }
}

pub(super) unsafe fn register(sup: &Own, fib: &Fib) {
    let s = sup.raw();
    let fid = num(s, 1);
    set_num(s, 1, fid + 1);
    drop(on_complete(fib, true, clo(sup_done_k, &[s, imm(fid)])));
    put(s, 0, al_add(at(s, 0), fid, fib.0.clone()));
    set_num(s, 2, num(s, 2) + 1);
}

extern "C-unwind" fn sup_done_k(c: u64, result: u64) -> u64 {
    unsafe {
        drop(Own(result));
        clo(sup_done_eff, &[cap(c, 0), cap(c, 1)]).into_raw()
    }
}

extern "C-unwind" fn sup_done_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let (s, fid) = (cap(c, 0), (cap(c, 1) as i64) >> 1);
        set_num(s, 2, num(s, 2) - 1);
        put(s, 0, al_del(at(s, 0), fid));
        UNIT
    }
}

pub(super) unsafe fn sequential(sup: Own, par: Own) -> Own {
    node(ASYNC, [clo(seq_k, &[sup.raw(), par.raw()])])
}

extern "C-unwind" fn seq_k(c: u64, cb: u64) -> u64 {
    unsafe {
        let cb = Own(cb);
        clo(seq_eff, &[cap(c, 0), cap(c, 1), cb.raw()]).into_raw()
    }
}

extern "C-unwind" fn seq_eff(c: u64, _: u64) -> u64 {
    unsafe { run_par(Own::share(cap(c, 0)), Own::share(cap(c, 1)), Own::share(cap(c, 2))).into_raw() }
}

extern "C-unwind" fn kill_all_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let (err, sup, cb) = (cap(c, 0), cap(c, 1), cap(c, 2));
        if num(sup, 2) == 0 { return run_eff(Own::share(cb)).into_raw() }
        let st = node(BOX, [Own::int(0), nul()]);
        let snapshot = at(sup, 0);
        let mut l = snapshot.raw();
        while l != NUL {
            let fid = num(raw(l, 0), 0);
            if let Some(fib) = al_find(raw(sup, 0), fid) {
                set_num(st.raw(), 0, num(st.raw(), 0) + 1);
                let k = clo(kill_all_k, &[st.raw(), imm(fid), cb]);
                let canceler = kill(&Fib(fib), Own::share(err), k);
                put(st.raw(), 1, al_add(at(st.raw(), 1), fid, canceler));
            }
            l = raw(l, 1);
        }
        put(sup, 0, nul());
        set_num(sup, 1, 0);
        set_num(sup, 2, 0);
        clo(kill_all_cancel_k, &[st.raw()]).into_raw()
    }
}

extern "C-unwind" fn kill_all_k(c: u64, result: u64) -> u64 {
    unsafe {
        let r = Own(result);
        clo(kill_all_done, &[cap(c, 0), cap(c, 1), cap(c, 2), r.raw()]).into_raw()
    }
}

extern "C-unwind" fn kill_all_done(c: u64, unit: u64) -> u64 {
    unsafe {
        drop(Own(unit));
        let (st, fid, cb) = (cap(c, 0), (cap(c, 1) as i64) >> 1, cap(c, 2));
        let result = Own::share(cap(c, 3));
        put(st, 1, al_del(at(st, 1), fid));
        set_num(st, 0, num(st, 0) - 1);
        if tagof(result.raw()) == LEFT {
            let e = at(result.raw(), 0);
            spawn(async move {
                tokio::time::sleep(Duration::ZERO).await;
                exit_uncaught(&e)
            });
        }
        if num(st, 0) == 0 { run_eff(Own::share(cb)); }
        UNIT
    }
}

extern "C-unwind" fn kill_all_cancel_k(c: u64, err: u64) -> u64 {
    unsafe {
        drop(Own(err));
        node(SYNC, [clo(kill_all_run, &[cap(c, 0)])]).into_raw()
    }
}

extern "C-unwind" fn kill_all_run(c: u64, _: u64) -> u64 {
    unsafe {
        let mut l = raw(cap(c, 0), 1);
        while l != NUL {
            run_eff(at(raw(l, 0), 1));
            l = raw(l, 1);
        }
        UNIT
    }
}

extern "C-unwind" fn sup_fiber_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let sup = node(SUPERVISOR, [nul(), Own::int(0), Own::int(0)]);
        let fib = Fib::new(Own::share(cap(c, 0)), sup.clone());
        let p = rt_alloc(REC, 4);
        *p.add(1) = FIBER_L;
        *p.add(2) = fib.record().into_raw();
        *p.add(3) = SUPERVISOR_L;
        *p.add(4) = sup.into_raw();
        p as u64
    }
}

#[no_mangle]
pub unsafe extern "C" fn rt_make_supervised(_: u64, aff: u64) -> u64 { clo(sup_fiber_eff, &[aff]).into_raw() }

#[no_mangle]
pub unsafe extern "C" fn rt_kill_all(err: u64, sup: u64, cb: u64) -> u64 { clo(kill_all_eff, &[err, sup, cb]).into_raw() }

#[no_mangle]
pub unsafe extern "C" fn rt_par_map(f: u64, a: u64) -> u64 { node(PARMAP, [Own::share(f), Own::share(a), Own(EMPTY)]).into_raw() }

#[no_mangle]
pub unsafe extern "C" fn rt_par_apply(a: u64, b: u64) -> u64 { node(PARAPPLY, [Own::share(a), Own::share(b), Own(EMPTY)]).into_raw() }

#[no_mangle]
pub unsafe extern "C" fn rt_par_alt(a: u64, b: u64) -> u64 { node(PARALT, [Own::share(a), Own::share(b), Own(EMPTY)]).into_raw() }

#[no_mangle]
pub unsafe extern "C" fn rt_aff_seq(par: u64) -> u64 { node(SEQ, [Own::share(par)]).into_raw() }
