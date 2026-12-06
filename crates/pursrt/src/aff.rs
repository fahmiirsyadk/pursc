//! `Aff` from the `aff` package, interpreted on the program's event loop. An Aff value is a cell tagged with its
//! constructor and holding the same fields as in Aff.js, and `run` is Aff.js's fiber state machine. A fiber is a FIBER
//! cell that holds the machine's state in its fields, so the closures handed to PureScript and the scheduled
//! resumptions share it by reference count. The PureScript record `Fiber` holds the closures that drive it.
use crate::effect::{attempt, cap, catching, effect, take_thrown};
use crate::string::text;
use crate::registry::label;
use crate::registry::*;
use crate::{dec, field, imm, inc, rt_alloc, rt_apply, tag, TRUE, UNIT};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::{oneshot, Notify};
use tokio::task::LocalSet;

mod par;

const NIL: u64 = UNIT;
const LEFT: u64 = 0;

const SUSPENDED: i64 = 0;
const CONTINUE: i64 = 1;
const STEP_BIND: i64 = 2;
const STEP_RESULT: i64 = 3;
const PENDING: i64 = 4;
const RETURN: i64 = 5;
const COMPLETED: i64 = 6;

const STATUS: usize = 0;
const STEP: usize = 1;
const FAIL: usize = 2;
const BHEAD: usize = 3;
const BTAIL: usize = 4;
const ATTEMPTS: usize = 5;
const INTERRUPT: usize = 6;
const BRACKETS: usize = 7;
const JOIN_ID: usize = 8;
const JOINS: usize = 9;
const RETHROW: usize = 10;
const RUN_TICK: usize = 11;
const SUP: usize = 12;
const FIBER_FIELDS: usize = 13;

/// An owned reference to a value. Dropping it releases the reference.
pub(crate) struct Own(pub(crate) u64);

impl Own {
    pub(crate) fn share(v: u64) -> Own { unsafe { inc(v) }; Own(v) }
    fn nil() -> Own { Own(NIL) }
    fn int(n: i64) -> Own { Own(imm(n)) }
    pub(crate) fn raw(&self) -> u64 { self.0 }
    fn is_nil(&self) -> bool { self.0 == NIL }
    pub(crate) fn into_raw(self) -> u64 { let v = self.0; std::mem::forget(self); v }
}

impl Clone for Own {
    fn clone(&self) -> Own { Own::share(self.0) }
}

impl Drop for Own {
    fn drop(&mut self) { unsafe { dec(self.0) } }
}

/// The event loop every async operation runs on: the program's thread drives it, and the server runs on it too.
pub struct Loop {
    rt: Runtime,
    local: LocalSet,
    tasks: Cell<usize>,
    idle: Notify,
    timers: RefCell<HashMap<i64, oneshot::Sender<()>>>,
    next: Cell<i64>,
}

static mut LOOP: Option<Loop> = None;

pub fn event_loop() -> &'static Loop {
    unsafe {
        if LOOP.is_none() {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
            LOOP = Some(Loop { rt, local: LocalSet::new(), tasks: Cell::new(0), idle: Notify::new(), timers: RefCell::new(HashMap::new()), next: Cell::new(0) });
        }
        LOOP.as_ref().unwrap()
    }
}

pub fn started() -> bool { unsafe { LOOP.is_some() } }

struct Done;

impl Drop for Done {
    fn drop(&mut self) {
        let l = event_loop();
        l.tasks.set(l.tasks.get() - 1);
        if l.tasks.get() == 0 { l.idle.notify_one() }
    }
}

/// Runs `fut` on the event loop. The program does not exit while it is pending.
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    let l = event_loop();
    l.tasks.set(l.tasks.get() + 1);
    l.local.spawn_local(async move { let _done = Done; fut.await });
}

/// Runs `fut` on the event loop, driving every spawned task meanwhile.
pub fn block_on<F: Future>(fut: F) -> F::Output {
    let l = event_loop();
    l.local.block_on(&l.rt, fut)
}

/// Runs the event loop until no spawned task is pending. The program calls this after `main`.
#[cfg_attr(test, allow(dead_code))]
pub fn drive() {
    if let Some(l) = unsafe { LOOP.as_ref() } {
        l.local.block_on(&l.rt, async { while l.tasks.get() > 0 { l.idle.notified().await } });
    }
}

/// A cell of tag `t` holding `fs`; each field is consumed.
unsafe fn node<const N: usize>(t: u64, fs: [Own; N]) -> Own {
    let p = rt_alloc(t, N as u64);
    for (i, f) in fs.into_iter().enumerate() { *p.add(1 + i) = f.into_raw() }
    Own(p as u64)
}

/// Field `i` of a borrowed cell, as an owned reference.
unsafe fn at(c: u64, i: usize) -> Own { Own::share(*(c as *const u64).add(1 + i)) }

unsafe fn put(c: u64, i: usize, v: Own) {
    let p = (c as *mut u64).add(1 + i);
    let old = *p;
    *p = v.into_raw();
    dec(old)
}

unsafe fn tagof(v: u64) -> u64 { tag(v as *mut u64) }

unsafe fn int_of(v: u64) -> i64 { (v as i64) >> 1 }

unsafe fn left(v: Own) -> Own { node(LEFT, [v]) }

unsafe fn right(v: Own) -> Own { node(LEFT + 1, [v]) }

unsafe fn apply(f: Own, x: Own) -> Own { Own(rt_apply(f.into_raw(), x.into_raw())) }

/// Runs the effect `e`, which is consumed.
unsafe fn run_eff(e: Own) -> Own { apply(e, Own(UNIT)) }

unsafe fn clo(code: extern "C-unwind" fn(u64, u64) -> u64, caps: &[u64]) -> Own { Own(effect(code, caps)) }

#[derive(Clone)]
pub(crate) struct Fib(Own);

impl Fib {
    fn new(aff: Own, sup: Own) -> Fib {
        let p = unsafe { rt_alloc(FIBER, FIBER_FIELDS as u64) };
        let init = [Own::int(SUSPENDED), aff, Own::nil(), Own::nil(), Own::nil(), Own::nil(), Own::nil(), Own::int(0), Own::int(0), Own::nil(), Own::int(1), Own::int(0), sup];
        for (i, v) in init.into_iter().enumerate() { unsafe { *p.add(1 + i) = v.into_raw() } }
        Fib(Own(p as u64))
    }
    fn p(&self) -> u64 { self.0.raw() }
    unsafe fn get(&self, i: usize) -> Own { at(self.p(), i) }
    unsafe fn set(&self, i: usize, v: Own) { put(self.p(), i, v) }
    unsafe fn num(&self, i: usize) -> i64 { int_of(*(self.p() as *const u64).add(1 + i)) }
    unsafe fn set_num(&self, i: usize, n: i64) { self.set(i, Own::int(n)) }
    unsafe fn interrupted(&self, tmp: &Own) -> bool {
        let intr = self.get(INTERRUPT);
        !intr.is_nil() && intr.raw() != tmp.raw() && self.num(BRACKETS) == 0
    }
    unsafe fn record(&self) -> Own {
        let p = rt_alloc(REC, 8);
        let fields = [
            (label::RUN, clo(run_m, &[self.p()])),
            (label::KILL, clo(kill1, &[self.p()])),
            (label::JOIN, clo(join1, &[self.p()])),
            (label::IS_SUSPENDED, clo(susp, &[self.p()])),
        ];
        for (i, (l, v)) in fields.into_iter().enumerate() {
            *p.add(1 + 2 * i) = l;
            *p.add(2 + 2 * i) = v.into_raw();
        }
        Own(p as u64)
    }
}

unsafe fn push(f: &Fib, item: Own) {
    let it = node(CONS, [item, f.get(ATTEMPTS), f.get(INTERRUPT)]);
    f.set(ATTEMPTS, it)
}

/// Parks the pending bind stack and pushes `frame` on the attempts, as Catch and Bracket do.
unsafe fn suspend(f: &Fib, frame: Own) {
    let bh = f.get(BHEAD);
    if !bh.is_nil() { push(f, node(RESUME, [bh, f.get(BTAIL)])) }
    f.set(BHEAD, Own::nil());
    f.set(BTAIL, Own::nil());
    push(f, frame);
}

/// Callback given to an async effect: when called with a result, it schedules the fiber's resumption.
extern "C-unwind" fn async_k(c: u64, res: u64) -> u64 {
    unsafe {
        let res = Own(res);
        clo(async_k_eff, &[cap(c, 0), cap(c, 1), res.raw()]).into_raw()
    }
}

extern "C-unwind" fn async_k_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let f = Fib(Own::share(cap(c, 0)));
        let local = int_of(cap(c, 1));
        if f.num(RUN_TICK) != local { return UNIT }
        f.set_num(RUN_TICK, local + 1);
        enqueue(Job::Resume(f, local, Own::share(cap(c, 2))));
        UNIT
    }
}

unsafe fn run(f: &Fib, tick: i64) {
    if !crate::trace::enabled() {
        run_inner(f, tick, None);
        return;
    }
    let t0 = std::time::Instant::now();
    let mut steps = 0u32;
    run_inner(f, tick, Some(&mut steps));
    crate::trace::aff_fiber_run(f.p(), steps, t0.elapsed().as_nanos() as u64, f.num(STATUS) as u8);
}

unsafe fn run_inner(f: &Fib, tick: i64, mut steps: Option<&mut u32>) {
    loop {
        if let Some(s) = steps.as_mut() { **s += 1; }
        match f.num(STATUS) {
            SUSPENDED => f.set_num(STATUS, CONTINUE),
            STEP_BIND => {
                f.set_num(STATUS, CONTINUE);
                let (head, arg) = (f.get(BHEAD), f.get(STEP));
                match catching(|| apply(head, arg)) {
                    Ok(next) => f.set(STEP, next),
                    Err(()) => {
                        f.set_num(STATUS, RETURN);
                        f.set(FAIL, left(Own(take_thrown())));
                        f.set(STEP, Own::nil());
                    }
                }
                let bt = f.get(BTAIL);
                if bt.is_nil() {
                    f.set(BHEAD, Own::nil())
                } else {
                    f.set(BHEAD, at(bt.raw(), 0));
                    f.set(BTAIL, at(bt.raw(), 1));
                }
            }
            STEP_RESULT => {
                let step = f.get(STEP);
                if tagof(step.raw()) == LEFT {
                    f.set_num(STATUS, RETURN);
                    f.set(FAIL, step);
                    f.set(STEP, Own::nil());
                } else if f.get(BHEAD).is_nil() {
                    f.set_num(STATUS, RETURN)
                } else {
                    f.set_num(STATUS, STEP_BIND);
                    f.set(STEP, at(step.raw(), 0));
                }
            }
            CONTINUE => {
                let step = f.get(STEP);
                let c = step.raw();
                match tagof(c) {
                    BIND => {
                        let bh = f.get(BHEAD);
                        if !bh.is_nil() {
                            let bt = f.get(BTAIL);
                            f.set(BTAIL, node(CONS, [bh, bt, Own::nil()]));
                        }
                        f.set(BHEAD, at(c, 1));
                        f.set(STEP, at(c, 0));
                    }
                    PURE => {
                        if f.get(BHEAD).is_nil() {
                            f.set_num(STATUS, RETURN);
                            f.set(STEP, right(at(c, 0)));
                        } else {
                            f.set_num(STATUS, STEP_BIND);
                            f.set(STEP, at(c, 0));
                        }
                    }
                    SYNC => {
                        f.set_num(STATUS, STEP_RESULT);
                        let next = match attempt(at(c, 0).raw()) {
                            Ok(v) => right(Own(v)),
                            Err(()) => left(Own(take_thrown())),
                        };
                        f.set(STEP, next);
                    }
                    ASYNC => {
                        let k = clo(async_k, &[f.p(), imm(tick)]);
                        match catching(|| run_eff(apply(at(c, 0), k))) {
                            Ok(canceler) => {
                                f.set_num(STATUS, PENDING);
                                f.set(STEP, canceler);
                                return;
                            }
                            Err(()) => {
                                f.set_num(STATUS, STEP_RESULT);
                                f.set(STEP, left(Own(take_thrown())));
                            }
                        }
                    }
                    THROW => {
                        f.set_num(STATUS, RETURN);
                        f.set(FAIL, left(at(c, 0)));
                        f.set(STEP, Own::nil());
                    }
                    CATCH => {
                        let inner = at(c, 0);
                        suspend(f, step);
                        f.set_num(STATUS, CONTINUE);
                        f.set(STEP, inner);
                    }
                    BRACKET => {
                        let inner = at(c, 0);
                        f.set_num(BRACKETS, f.num(BRACKETS) + 1);
                        suspend(f, step);
                        f.set_num(STATUS, CONTINUE);
                        f.set(STEP, inner);
                    }
                    FORK => {
                        f.set_num(STATUS, STEP_RESULT);
                        let sup = f.get(SUP);
                        let child = Fib::new(at(c, 1), sup.clone());
                        if !sup.is_nil() { par::register(&sup, &child) }
                        if *(c as *const u64).add(1) == TRUE { fiber_run(&child) }
                        f.set(STEP, right(child.record()));
                    }
                    SEQ => {
                        f.set(STEP, par::sequential(f.get(SUP), at(c, 0)));
                    }
                    _ => panic!("pursc: unknown Aff constructor"),
                }
            }
            RETURN => {
                f.set(BHEAD, Own::nil());
                f.set(BTAIL, Own::nil());
                let att = f.get(ATTEMPTS);
                if att.is_nil() {
                    f.set_num(STATUS, COMPLETED);
                    let (intr, fail, step) = (f.get(INTERRUPT), f.get(FAIL), f.get(STEP));
                    f.set(STEP, if !intr.is_nil() { intr } else if !fail.is_nil() { fail } else { step });
                } else {
                    let (tmp, attempt) = (at(att.raw(), 2), at(att.raw(), 0));
                    f.set(ATTEMPTS, at(att.raw(), 1));
                    let a = attempt.raw();
                    let (intr, fail, step) = (f.get(INTERRUPT), f.get(FAIL), f.get(STEP));
                    match tagof(a) {
                        CATCH => {
                            if f.interrupted(&tmp) {
                                f.set_num(STATUS, RETURN)
                            } else if !fail.is_nil() {
                                f.set_num(STATUS, CONTINUE);
                                f.set(STEP, apply(at(a, 1), at(fail.raw(), 0)));
                                f.set(FAIL, Own::nil());
                            }
                        }
                        RESUME => {
                            if f.interrupted(&tmp) || !fail.is_nil() {
                                f.set_num(STATUS, RETURN)
                            } else {
                                f.set(BHEAD, at(a, 0));
                                f.set(BTAIL, at(a, 1));
                                f.set_num(STATUS, STEP_BIND);
                                f.set(STEP, at(step.raw(), 0));
                            }
                        }
                        BRACKET => {
                            let bracket = f.num(BRACKETS) - 1;
                            f.set_num(BRACKETS, bracket);
                            if fail.is_nil() {
                                let result = at(step.raw(), 0);
                                let release = node(RELEASE, [at(a, 1), at(a, 2), at(a, 3), result.clone()]);
                                let rest = f.get(ATTEMPTS);
                                f.set(ATTEMPTS, node(CONS, [release, rest, tmp.clone()]));
                                if intr.raw() == tmp.raw() || bracket > 0 {
                                    f.set_num(STATUS, CONTINUE);
                                    f.set(STEP, apply(at(a, 4), result));
                                }
                            }
                        }
                        RELEASE => {
                            push(f, node(FINALIZED, [step.clone(), fail.clone()]));
                            f.set_num(STATUS, CONTINUE);
                            let result = at(a, 3);
                            let aff = if f.interrupted(&tmp) {
                                apply(apply(at(a, 0), at(intr.raw(), 0)), result.clone())
                            } else if !fail.is_nil() {
                                apply(apply(at(a, 1), at(fail.raw(), 0)), result.clone())
                            } else {
                                apply(apply(at(a, 2), at(step.raw(), 0)), result.clone())
                            };
                            f.set(STEP, aff);
                            f.set(FAIL, Own::nil());
                            f.set_num(BRACKETS, f.num(BRACKETS) + 1);
                        }
                        FINALIZER => {
                            f.set_num(BRACKETS, f.num(BRACKETS) + 1);
                            push(f, node(FINALIZED, [step, fail]));
                            f.set_num(STATUS, CONTINUE);
                            f.set(STEP, at(a, 0));
                        }
                        FINALIZED => {
                            f.set_num(BRACKETS, f.num(BRACKETS) - 1);
                            f.set_num(STATUS, RETURN);
                            f.set(STEP, at(a, 0));
                            f.set(FAIL, at(a, 1));
                        }
                        _ => panic!("pursc: unknown Aff frame"),
                    }
                }
            }
            COMPLETED => {
                let mut handlers = vec![];
                let mut list = f.get(JOINS);
                while !list.is_nil() {
                    handlers.push(at(list.raw(), 0));
                    list = at(list.raw(), 1);
                }
                let step = f.get(STEP);
                let mut rethrow = f.num(RETHROW) != 0;
                for j in handlers.into_iter().rev() {
                    rethrow = rethrow && int_of(*(j.raw() as *const u64).add(2)) != 0;
                    run_eff(apply(at(j.raw(), 2), step.clone()));
                }
                f.set(JOINS, Own::nil());
                f.set_num(RETHROW, rethrow as i64);
                let (intr, fail) = (f.get(INTERRUPT), f.get(FAIL));
                if !intr.is_nil() && !fail.is_nil() {
                    throw_later(f.clone(), fail, false)
                } else if tagof(step.raw()) == LEFT && rethrow {
                    throw_later(f.clone(), step, true)
                }
                return;
            }
            _ => return,
        }
    }
}

/// An uncaught error ends the process, as Node does. Like Node's `setTimeout` throw, it happens after the current
/// turn, and only if no join has taken the error in the meantime when `check` is set.
unsafe fn throw_later(f: Fib, e: Own, check: bool) {
    spawn(async move {
        tokio::time::sleep(Duration::ZERO).await;
        unsafe {
            if !check || f.num(RETHROW) != 0 { exit_uncaught(&e) }
        }
    });
}

unsafe fn exit_uncaught(e: &Own) -> ! {
    let msg = text(*(at(e.raw(), 0).raw() as *const u64).add(1));
    eprintln!("[pursc] uncaught exception: {msg}");
    std::process::exit(1)
}

unsafe fn on_complete(f: &Fib, rethrow: bool, handler: Own) -> Own {
    if f.num(STATUS) == COMPLETED {
        f.set_num(RETHROW, (f.num(RETHROW) != 0 && rethrow) as i64);
        run_eff(apply(handler, f.get(STEP)));
        return clo(noop, &[]);
    }
    let jid = f.num(JOIN_ID);
    f.set_num(JOIN_ID, jid + 1);
    let entry = node(JOIN, [Own::int(jid), Own::int(rethrow as i64), handler]);
    f.set(JOINS, node(CONS, [entry, f.get(JOINS), Own::nil()]));
    clo(cancel_join, &[f.p(), imm(jid)])
}

extern "C-unwind" fn cancel_join(c: u64, _: u64) -> u64 {
    unsafe {
        let f = Fib(Own::share(cap(c, 0)));
        let jid = int_of(cap(c, 1));
        let mut kept = vec![];
        let mut list = f.get(JOINS);
        while !list.is_nil() {
            let entry = at(list.raw(), 0);
            if int_of(*(entry.raw() as *const u64).add(1)) != jid { kept.push(entry) }
            list = at(list.raw(), 1);
        }
        let mut out = Own::nil();
        for e in kept.into_iter().rev() { out = node(CONS, [e, out, Own::nil()]) }
        f.set(JOINS, out);
        UNIT
    }
}

extern "C-unwind" fn noop(_: u64, _: u64) -> u64 { UNIT }

unsafe fn kill(f: &Fib, error: Own, cb: Own) -> Own {
    if f.num(STATUS) == COMPLETED {
        run_eff(apply(cb, right(Own(UNIT))));
        return clo(noop, &[]);
    }
    let canceler = on_complete(f, false, clo(kill_done, &[cb.raw()]));
    match f.num(STATUS) {
        SUSPENDED => {
            f.set(INTERRUPT, left(error));
            f.set_num(STATUS, COMPLETED);
            f.set(STEP, f.get(INTERRUPT));
            run(f, f.num(RUN_TICK));
        }
        PENDING => {
            if f.get(INTERRUPT).is_nil() { f.set(INTERRUPT, left(error.clone())) }
            if f.num(BRACKETS) == 0 {
                push(f, node(FINALIZER, [apply(f.get(STEP), error)]));
                f.set_num(STATUS, RETURN);
                f.set(STEP, Own::nil());
                f.set(FAIL, Own::nil());
                let tick = f.num(RUN_TICK) + 1;
                f.set_num(RUN_TICK, tick);
                run(f, tick);
            }
        }
        _ => {
            if f.get(INTERRUPT).is_nil() { f.set(INTERRUPT, left(error)) }
            if f.num(BRACKETS) == 0 {
                f.set_num(STATUS, RETURN);
                f.set(STEP, Own::nil());
                f.set(FAIL, Own::nil());
            }
        }
    }
    canceler
}

extern "C-unwind" fn kill_done(c: u64, step: u64) -> u64 {
    unsafe {
        drop(Own(step));
        apply(Own::share(cap(c, 0)), right(Own(UNIT))).into_raw()
    }
}

unsafe fn join(f: &Fib, cb: Own) -> Own {
    let canceler = on_complete(f, false, cb);
    if f.num(STATUS) == SUSPENDED { run(f, f.num(RUN_TICK)) }
    canceler
}

unsafe fn fiber_run(f: &Fib) {
    if f.num(STATUS) != SUSPENDED { return }
    if SCHED.draining { run(f, f.num(RUN_TICK)) } else { enqueue(Job::Run(f.clone())) }
}

extern "C-unwind" fn run_m(c: u64, _: u64) -> u64 {
    unsafe { fiber_run(&Fib(Own::share(cap(c, 0)))); UNIT }
}

extern "C-unwind" fn kill1(c: u64, e: u64) -> u64 {
    unsafe {
        let e = Own(e);
        clo(kill2, &[cap(c, 0), e.raw()]).into_raw()
    }
}

extern "C-unwind" fn kill2(c: u64, cb: u64) -> u64 {
    unsafe {
        let cb = Own(cb);
        clo(kill3, &[cap(c, 0), cap(c, 1), cb.raw()]).into_raw()
    }
}

extern "C-unwind" fn kill3(c: u64, _: u64) -> u64 {
    unsafe { kill(&Fib(Own::share(cap(c, 0))), Own::share(cap(c, 1)), Own::share(cap(c, 2))).into_raw() }
}

extern "C-unwind" fn join1(c: u64, cb: u64) -> u64 {
    unsafe {
        let cb = Own(cb);
        clo(join2, &[cap(c, 0), cb.raw()]).into_raw()
    }
}

extern "C-unwind" fn join2(c: u64, _: u64) -> u64 {
    unsafe { join(&Fib(Own::share(cap(c, 0))), Own::share(cap(c, 1))).into_raw() }
}

extern "C-unwind" fn susp(c: u64, _: u64) -> u64 {
    unsafe { imm((Fib(Own::share(cap(c, 0))).num(STATUS) == SUSPENDED) as i64) }
}

enum Job {
    Run(Fib),
    Resume(Fib, i64, Own),
}

struct Scheduler {
    queue: VecDeque<Job>,
    draining: bool,
}

static mut SCHED: Scheduler = Scheduler { queue: VecDeque::new(), draining: false };

unsafe fn enqueue(job: Job) {
    SCHED.queue.push_back(job);
    if !SCHED.draining { drain() }
}

struct Draining;

impl Drop for Draining {
    fn drop(&mut self) { unsafe { SCHED.draining = false } }
}

unsafe fn drain() {
    SCHED.draining = true;
    let _draining = Draining;
    while let Some(job) = SCHED.queue.pop_front() {
        match job {
            Job::Run(f) => {
                let tick = f.num(RUN_TICK);
                run(&f, tick)
            }
            Job::Resume(f, local, res) => {
                if f.num(RUN_TICK) != local + 1 { continue }
                f.set_num(STATUS, STEP_RESULT);
                f.set(STEP, res);
                run(&f, local + 1);
            }
        }
    }
}

extern "C-unwind" fn fiber_eff(c: u64, _: u64) -> u64 {
    unsafe { Fib::new(Own::share(cap(c, 0)), Own::nil()).record().into_raw() }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_make_fiber(_util: u64, aff: u64) -> u64 { clo(fiber_eff, &[aff]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_run_aff(k: u64, aff: u64) -> u64 { clo(run_aff_eff, &[aff, k]).into_raw() }

extern "C-unwind" fn run_aff_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let f = Fib::new(Own::share(cap(c, 0)), Own::nil());
        drop(on_complete(&f, false, Own::share(cap(c, 1))));
        fiber_run(&f);
        UNIT
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_pure(a: u64) -> u64 { node(PURE, [Own::share(a)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_throw(e: u64) -> u64 { node(THROW, [Own::share(e)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_catch(a: u64, k: u64) -> u64 { node(CATCH, [Own::share(a), Own::share(k)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_bind(a: u64, k: u64) -> u64 { node(BIND, [Own::share(a), Own::share(k)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_map(f: u64, a: u64) -> u64 { node(BIND, [Own::share(a), clo(map_k, &[f])]).into_raw() }

extern "C-unwind" fn map_k(c: u64, x: u64) -> u64 {
    unsafe { node(PURE, [apply(Own::share(cap(c, 0)), Own(x))]).into_raw() }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_fork(immediate: u64, a: u64) -> u64 { node(FORK, [Own(immediate), Own::share(a)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_sync(e: u64) -> u64 { node(SYNC, [Own::share(e)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_async(f: u64) -> u64 { node(ASYNC, [Own::share(f)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_bracket(acq: u64, opts: u64, k: u64) -> u64 {
    let fs = [Own::share(acq), Own::share(field(opts, label::KILLED)), Own::share(field(opts, label::FAILED)), Own::share(field(opts, label::COMPLETED)), Own::share(k)];
    node(BRACKET, fs).into_raw()
}

/// `Milliseconds` is a boxed Number: its one raw field holds the f64 bits.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_aff_delay(right: u64, ms: u64) -> u64 { node(ASYNC, [clo(delay_f, &[right, ms])]).into_raw() }

extern "C-unwind" fn delay_f(c: u64, k: u64) -> u64 {
    unsafe {
        let k = Own(k);
        clo(delay_eff, &[cap(c, 0), cap(c, 1), k.raw()]).into_raw()
    }
}

extern "C-unwind" fn delay_eff(c: u64, _: u64) -> u64 {
    unsafe {
        let (right, k) = (Own::share(cap(c, 0)), Own::share(cap(c, 2)));
        let ms = f64::from_bits(*(cap(c, 1) as *const u64).add(1));
        let l = event_loop();
        let id = l.next.get() + 1;
        l.next.set(id);
        let (cancel, cancelled) = oneshot::channel::<()>();
        spawn(async move {
            let fired = tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(ms.max(0.0) as u64)) => true,
                _ = cancelled => false,
            };
            if fired {
                event_loop().timers.borrow_mut().remove(&id);
                run_eff(apply(k, apply(right, Own(UNIT))));
            }
        });
        l.timers.borrow_mut().insert(id, cancel);
        clo(cancel_delay, &[imm(id)]).into_raw()
    }
}

extern "C-unwind" fn cancel_delay(c: u64, err: u64) -> u64 {
    unsafe {
        drop(Own(err));
        node(SYNC, [clo(clear_delay, &[cap(c, 0)])]).into_raw()
    }
}

extern "C-unwind" fn clear_delay(c: u64, _: u64) -> u64 {
    unsafe {
        if let Some(cancel) = event_loop().timers.borrow_mut().remove(&int_of(cap(c, 0))) { let _ = cancel.send(()); }
        UNIT
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_unsafe_partial(f: u64) -> u64 { inc(f); rt_apply(f, UNIT) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crash_with(msg: u64) -> u64 {
    crate::effect::throw(rt_error(msg))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_error(msg: u64) -> u64 { node(ERR, [Own::share(msg)]).into_raw() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_message(e: u64) -> u64 { Own::share(*(e as *const u64).add(1)).into_raw() }
