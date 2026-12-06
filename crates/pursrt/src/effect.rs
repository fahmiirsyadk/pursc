//! `Effect` values: closures that run when applied to `unit`. Also console output, refs, assertions and the
//! exceptions that end the program. A foreign effect takes `unit` as its last argument (see the compiler's
//! `foreign/effect.rs`), so its runtime function does the work directly.
use super::*;
use crate::array::elems;
use crate::aff::Own;
use crate::string::{new_str, utf8};
use std::io::Write;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::time::Instant;

/// The prelude test's `throwErr`: an effect that ends the program with the message.
extern "C-unwind" fn throw_err_code(f: u64, _: u64) -> u64 { unsafe { uncaught(&utf8(cap(f, 0))) } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_test_throw_err(msg: u64) -> u64 { effect(throw_err_code, &[msg]) }

/// The indentation of `console.group`, in spaces.
static mut INDENT: usize = 0;
static mut TIMERS: Vec<(Vec<u8>, Instant)> = Vec::new();

/// Writes a line to stdout or stderr, indented by the open groups as Node's console does.
unsafe fn emit(err: bool, s: &[u8]) {
    let pad = " ".repeat(INDENT);
    let mut out = pad.as_bytes().to_vec();
    for &b in s {
        out.push(b);
        if b == b'\n' { out.extend_from_slice(pad.as_bytes()) }
    }
    out.push(b'\n');
    if err { let _ = std::io::stderr().write_all(&out); } else { let _ = std::io::stdout().write_all(&out); }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_print(s: u64) -> u64 {
    emit(false, &utf8(s));
    0
}

/// Ends the program with an uncaught exception, as Node does: the message goes to stderr and the exit status is 1.
/// Standard output is flushed by `process::exit`.
pub(crate) unsafe fn uncaught(msg: &[u8]) -> ! {
    eprintln!("[pursc] uncaught exception: {}", String::from_utf8_lossy(msg));
    std::process::exit(1)
}

/// Ends the process for an `Error` nothing caught: its message, then its stack trace when it has one.
pub(crate) unsafe fn uncaught_error(e: u64) -> ! {
    let stack = utf8(*(e as *const u64).add(2));
    if stack.is_empty() { uncaught(&utf8(*(e as *const u64).add(1))) }
    uncaught(&[&utf8(*(e as *const u64).add(1))[..], b"\n", &stack].concat())
}

pub(crate) unsafe fn effect(code: extern "C-unwind" fn(u64, u64) -> u64, caps: &[u64]) -> u64 {
    let p = rt_alloc(CLO, 1 + caps.len() as u64);
    *p.add(1) = code as usize as u64;
    for (i, &c) in caps.iter().enumerate() { inc(c); *p.add(2 + i) = c; }
    p as u64
}

pub(crate) unsafe fn cap(f: u64, i: usize) -> u64 { *(f as *const u64).add(2 + i) }

/// Runs a borrowed effect; the result is owned.
unsafe fn run(e: u64) -> u64 { inc(e); rt_apply(e, UNIT) }

/// `f x`, with `f` and `x` borrowed; the result is owned.
unsafe fn ap(f: u64, x: u64) -> u64 { inc(f); inc(x); rt_apply(f, x) }

extern "C-unwind" fn pure_code(f: u64, _: u64) -> u64 { unsafe { let a = cap(f, 0); inc(a); a } }

extern "C-unwind" fn bind_code(f: u64, _: u64) -> u64 {
    unsafe {
        let a = run(cap(f, 0));
        let k = cap(f, 1);
        inc(k);
        rt_apply(rt_apply(k, a), UNIT)
    }
}

extern "C-unwind" fn until_code(f: u64, _: u64) -> u64 { unsafe { while run(cap(f, 0)) != TRUE {} UNIT } }

extern "C-unwind" fn while_code(f: u64, _: u64) -> u64 { unsafe { while run(cap(f, 0)) == TRUE { dec(run(cap(f, 1))) } UNIT } }

extern "C-unwind" fn for_code(f: u64, _: u64) -> u64 {
    unsafe {
        let (lo, hi, g) = (cap(f, 0) as i64 >> 1, cap(f, 1) as i64 >> 1, cap(f, 2));
        for i in lo..hi {
            inc(g);
            dec(rt_apply(rt_apply(g, (i << 1 | 1) as u64), UNIT));
        }
        UNIT
    }
}

extern "C-unwind" fn log_code(f: u64, _: u64) -> u64 { unsafe { rt_print(cap(f, 0)) } ; UNIT }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pure_e(a: u64) -> u64 { effect(pure_code, &[a]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bind_e(m: u64, k: u64) -> u64 { effect(bind_code, &[m, k]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_until_e(e: u64) -> u64 { effect(until_code, &[e]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_while_e(c: u64, e: u64) -> u64 { effect(while_code, &[c, e]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_for_e(lo: u64, hi: u64, g: u64) -> u64 { effect(for_code, &[lo, hi, g]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_log_e(s: u64) -> u64 { effect(log_code, &[s]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_foreach_e(xs: u64, f: u64, _: u64) -> u64 {
    for &x in elems(xs) { dec(rt_apply(ap(f, x), UNIT)) }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ref_new(v: u64, _: u64) -> u64 {
    inc(v);
    let p = rt_alloc(REF, 1);
    *p.add(1) = v;
    p as u64
}

/// The ref is made first so that `f` can receive it; its result becomes the value.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ref_new_with_self(f: u64, _: u64) -> u64 {
    let cell = Own(rt_alloc(REF, 1) as u64);
    let p = cell.raw() as *mut u64;
    *p.add(1) = UNIT;
    let v = ap(f, cell.raw());
    let old = *p.add(1);
    *p.add(1) = v;
    dec(old);
    crate::cycle::candidate(cell.raw(), v);
    cell.into_raw()
}

/// A store of the cell `v` into `cell` that generated code made inline: buffers `cell` for the cycle collector.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cycle_store(cell: u64, v: u64) -> u64 {
    crate::cycle::candidate(cell, v);
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ref_read(r: u64, _: u64) -> u64 {
    let v = *(r as *const u64).add(1);
    inc(v);
    v
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ref_write(v: u64, r: u64, _: u64) -> u64 {
    inc(v);
    let p = r as *mut u64;
    let old = *p.add(1);
    *p.add(1) = v;
    dec(old);
    crate::cycle::candidate(r, v);
    UNIT
}

/// `ST` `write` returns the value it stored.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_write(v: u64, r: u64, u: u64) -> u64 {
    rt_ref_write(v, r, u);
    inc(v);
    v
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_error(s: u64, _: u64) -> u64 {
    emit(true, &utf8(s));
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_info(s: u64, _: u64) -> u64 {
    emit(false, &utf8(s));
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_clear(_: u64) -> u64 { UNIT }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_group(s: u64, _: u64) -> u64 {
    emit(false, &utf8(s));
    INDENT += 2;
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_group_end(_: u64) -> u64 {
    INDENT = INDENT.saturating_sub(2);
    UNIT
}

/// Node prints a duration in milliseconds with three decimals (trailing zeros dropped) and from one second in seconds.
unsafe fn elapsed(label: &[u8], start: Instant) {
    let ms = start.elapsed().as_secs_f64() * 1e3;
    let t = if ms >= 1e3 { format!("{:.3}s", ms / 1e3) } else { format!("{ms:.3}").trim_end_matches('0').trim_end_matches('.').to_string() + "ms" };
    let mut line = label.to_vec();
    line.extend_from_slice(format!(": {t}").as_bytes());
    emit(false, &line);
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_time(s: u64, _: u64) -> u64 {
    let label = utf8(s).to_vec();
    if TIMERS.iter().any(|(l, _)| *l == label) {
        eprintln!("(node) Warning: Label '{}' already exists for console.time()", String::from_utf8_lossy(&label));
    } else {
        TIMERS.push((label, Instant::now()));
    }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_time_log(s: u64, _: u64) -> u64 {
    if let Some((l, t)) = TIMERS.iter().find(|(l, _)| l.as_slice() == &*utf8(s)) { elapsed(l, *t) }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_console_time_end(s: u64, _: u64) -> u64 {
    if let Some(i) = TIMERS.iter().position(|(l, _)| l.as_slice() == &*utf8(s)) {
        let (l, t) = TIMERS.remove(i);
        elapsed(&l, t);
    }
    UNIT
}

/// The exception being thrown: an owned Error cell, taken by the `catchException` or Aff step that catches it.
static mut THROWN: u64 = 0;
/// Enclosing `catchException` and Aff steps. A throw with none of them open ends the program as an uncaught error.
static mut HANDLERS: usize = 0;
/// Exceptions a handler caught. Each one may have skipped frames that owned cells, which leak (see `Thrown`).
pub(crate) static mut CAUGHT: u64 = 0;

/// Unwinding payload of a thrown exception. The generated frames a throw skips have no cleanup, so the cells they
/// own leak, and `--checked` reports them as live at exit.
struct Thrown;

/// Runs `f` inside a handler. An exception it throws is returned as `Err`, with the Error owned by `THROWN` (see
/// `take_thrown`). Any other panic is resumed.
pub(crate) unsafe fn catching<T>(f: impl FnOnce() -> T) -> Result<T, ()> {
    HANDLERS += 1;
    let r = catch_unwind(AssertUnwindSafe(f));
    HANDLERS -= 1;
    match r {
        Ok(v) => Ok(v),
        Err(p) if p.is::<Thrown>() => {
            CAUGHT += 1;
            Err(())
        }
        Err(p) => resume_unwind(p),
    }
}

/// Runs a borrowed effect inside a handler (see `catching`).
pub(crate) unsafe fn attempt(e: u64) -> Result<u64, ()> { catching(|| run(e)) }

/// The Error of the exception that `attempt` caught, owned by the caller.
pub(crate) unsafe fn take_thrown() -> u64 { std::mem::replace(&mut THROWN, 0) }

/// Throws the owned Error `e`: the nearest `catching` takes it, or the program ends if there is none.
pub(crate) unsafe fn throw(e: u64) -> ! {
    if HANDLERS == 0 { uncaught_error(e) }
    THROWN = e;
    resume_unwind(Box::new(Thrown))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_throw_exception(e: u64, _: u64) -> u64 {
    inc(e);
    throw(e)
}

/// A pattern match that no clause accepts. Node throws an `Error`, so a `checkThrows` or `catchException`
/// around the match catches it; with neither open the program ends with status 1.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pattern_fail() -> u64 {
    let msg = new_str(&[b"Failed pattern match"]);
    let e = crate::aff::rt_error(msg);
    dec(msg);
    throw(e)
}

/// `show`: the first line of Node's `err.stack`, the name and message. The frames are only in `stack`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_show_error(e: u64) -> u64 { new_str(&[b"Error: ", &utf8(*(e as *const u64).add(1))]) }

/// `checkThrows fn`: whether `fn ()` throws. Its result is discarded.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_check_throws(f: u64, _: u64) -> u64 {
    match catching(|| dec(ap(f, UNIT))) {
        Ok(()) => FALSE,
        Err(()) => {
            dec(take_thrown());
            TRUE
        }
    }
}

/// `catchException handler effect`: runs `effect`, and on an exception runs the effect that `handler` returns for it.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_catch_exception(h: u64, e: u64, _: u64) -> u64 {
    match attempt(e) {
        Ok(v) => v,
        Err(()) => {
            let err = Own(take_thrown());
            let eff = Own(ap(h, err.raw()));
            run(eff.raw())
        }
    }
}

/// Error objects carry no name, so every error is an `Error`, as in Node's default.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_exception_name(_: u64) -> u64 { new_str(&[b"Error"]) }

/// `stack`: the name and message, then the frames where the error was made, as Node writes `err.stack`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_exception_stack(just: u64, _: u64, e: u64) -> u64 {
    let stack = utf8(*(e as *const u64).add(2));
    let sep: &[u8] = if stack.is_empty() { b"" } else { b"\n" };
    let s = new_str(&[b"Error: ", &utf8(*(e as *const u64).add(1)), sep, &stack]);
    inc(just);
    rt_apply(just, s)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_assert(msg: u64, ok: u64, _: u64) -> u64 {
    if ok != TRUE { throw(crate::aff::rt_error(msg)) }
    UNIT
}
