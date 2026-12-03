//! `Effect` values: closures that run when applied to `unit`, and console output.
use super::*;
use crate::string::bytes;
use std::io::Write;

#[no_mangle]
pub unsafe extern "C" fn rt_print(s: u64) -> u64 {
    let mut out = std::io::stdout();
    let _ = out.write_all(bytes(s)).and_then(|_| out.write_all(b"\n"));
    0
}

pub(crate) unsafe fn effect(code: extern "C" fn(u64, u64) -> u64, caps: &[u64]) -> u64 {
    let p = rt_alloc(CLO, 1 + caps.len() as u64);
    *p.add(1) = code as usize as u64;
    for (i, &c) in caps.iter().enumerate() { inc(c); *p.add(2 + i) = c; }
    p as u64
}

pub(crate) unsafe fn cap(f: u64, i: usize) -> u64 { *(f as *const u64).add(2 + i) }

/// Runs a borrowed effect; the result is owned.
unsafe fn run(e: u64) -> u64 { inc(e); rt_apply(e, UNIT) }

extern "C" fn pure_code(f: u64, _: u64) -> u64 { unsafe { let a = cap(f, 0); inc(a); a } }

extern "C" fn bind_code(f: u64, _: u64) -> u64 {
    unsafe {
        let a = run(cap(f, 0));
        let k = cap(f, 1);
        inc(k);
        rt_apply(rt_apply(k, a), UNIT)
    }
}

extern "C" fn until_code(f: u64, _: u64) -> u64 { unsafe { while run(cap(f, 0)) != TRUE {} UNIT } }

extern "C" fn while_code(f: u64, _: u64) -> u64 { unsafe { while run(cap(f, 0)) == TRUE { dec(run(cap(f, 1))) } UNIT } }

extern "C" fn for_code(f: u64, _: u64) -> u64 {
    unsafe {
        let (lo, hi, g) = (cap(f, 0) as i64 >> 1, cap(f, 1) as i64 >> 1, cap(f, 2));
        for i in lo..hi {
            inc(g);
            dec(rt_apply(rt_apply(g, (i << 1 | 1) as u64), UNIT));
        }
        UNIT
    }
}

extern "C" fn log_code(f: u64, _: u64) -> u64 { unsafe { rt_print(cap(f, 0)) } ; UNIT }

#[no_mangle]
pub unsafe extern "C" fn rt_pure_e(a: u64) -> u64 { effect(pure_code, &[a]) }

#[no_mangle]
pub unsafe extern "C" fn rt_bind_e(m: u64, k: u64) -> u64 { effect(bind_code, &[m, k]) }

#[no_mangle]
pub unsafe extern "C" fn rt_until_e(e: u64) -> u64 { effect(until_code, &[e]) }

#[no_mangle]
pub unsafe extern "C" fn rt_while_e(c: u64, e: u64) -> u64 { effect(while_code, &[c, e]) }

#[no_mangle]
pub unsafe extern "C" fn rt_for_e(lo: u64, hi: u64, g: u64) -> u64 { effect(for_code, &[lo, hi, g]) }

#[no_mangle]
pub unsafe extern "C" fn rt_log_e(s: u64) -> u64 { effect(log_code, &[s]) }
