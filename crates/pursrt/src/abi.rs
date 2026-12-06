//! The C ABI that the external libraries build on: allocation, reference counts, cells, strings, effects, arrays
//! and the event loop. `crates/pursrt-ext` declares exactly these in its `sys.rs` and depends on nothing else here,
//! so the two archives share no object and a library written in another language could use them too.
use crate::aff;
use crate::effect;
use crate::string;
use crate::{dec, field, fields, inc, tag};
use std::alloc::{alloc, dealloc, Layout};
use std::future::Future;
use std::pin::Pin;

fn layout(n: usize) -> Layout { Layout::from_size_align(n.max(1), 8).expect("byte buffer layout") }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_inc(v: u64) { inc(v) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_dec(v: u64) { dec(v) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_tag(p: *mut u64) -> u64 { tag(p) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_fields(p: *mut u64) -> u64 { fields(p) as u64 }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_field(r: u64, label: u64) -> u64 { field(r, label) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_elems(a: u64) -> *const u64 { crate::array::elems(a).as_ptr() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_len(a: u64) -> u64 { crate::array::elems(a).len() as u64 }

/// A string from UTF-8 bytes; invalid sequences become U+FFFD.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_str(p: *const u8, n: u64) -> u64 { string::new_str(&[std::slice::from_raw_parts(p, n as usize)]) }

/// The UTF-8 bytes of a borrowed string, allocated for the caller, which frees them with `rt_free_bytes`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_utf8(s: u64, len: *mut u64) -> *mut u8 {
    let b = string::utf8(s).into_owned();
    *len = b.len() as u64;
    let p = alloc(layout(b.len()));
    std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
    p
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_free_bytes(p: *mut u8, n: u64) { dealloc(p, layout(n as usize)) }

/// A closure over `caps`, which are borrowed.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_effect(code: extern "C-unwind" fn(u64, u64) -> u64, caps: *const u64, n: u64) -> u64 {
    effect::effect(code, std::slice::from_raw_parts(caps, n as usize))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cap(f: u64, i: u64) -> u64 { effect::cap(f, i as usize) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uncaught(p: *const u8, n: u64) -> ! { effect::uncaught(std::slice::from_raw_parts(p, n as usize)) }

/// Throws an `Error` carrying `msg`, as `Effect.Exception.throwException` does: the nearest handler catches it, or the
/// process ends. The external libraries report Node's failures this way.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_throw(p: *const u8, n: u64) -> ! {
    let msg = string::new_str(&[std::slice::from_raw_parts(p, n as usize)]);
    let err = aff::rt_error(msg);
    dec(msg);
    effect::throw(err)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_stats_from_here() { crate::stats_from_here() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_report_stats() { crate::report_stats() }

#[no_mangle]
pub extern "C-unwind" fn rt_loop_started() -> u64 { aff::started() as u64 }

/// Runs a boxed future on the event loop, which the program does not leave while it is pending.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_spawn(fut: *mut u8) { aff::spawn(*Box::from_raw(fut as *mut Pin<Box<dyn Future<Output = ()>>>)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_block_on(fut: *mut u8) { aff::block_on(*Box::from_raw(fut as *mut Pin<Box<dyn Future<Output = ()>>>)) }

/// Builds an `OBJ` cell from `2 * n_pairs` owned `[key, value]` words.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_new(pairs: *const u64, n_pairs: u64) -> u64 {
    crate::object::new_obj(std::slice::from_raw_parts(pairs, 2 * n_pairs as usize))
}

/// Applies `f` to `x` inside `catching`: on success writes `*out` and returns 1, on thrown exception drops the
/// error and returns 0.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_try_apply(f: u64, x: u64, out: *mut u64) -> u64 {
    match effect::catching(|| crate::rt_apply(f, x)) {
        Ok(v) => { *out = v; 1 }
        Err(()) => { dec(effect::take_thrown()); 0 }
    }
}

#[no_mangle]
pub extern "C-unwind" fn rt_trace_enabled() -> u64 { crate::trace::enabled() as u64 }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_trace_http_start(req_id: u64, method: *const u8, method_len: u64, path: *const u8, path_len: u64, is_async: u64) {
    let m = std::str::from_utf8(std::slice::from_raw_parts(method, method_len as usize)).unwrap_or("");
    let p = std::str::from_utf8(std::slice::from_raw_parts(path, path_len as usize)).unwrap_or("");
    crate::trace::http_start(req_id, m, p, is_async != 0);
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_trace_http_end(req_id: u64, status: u64, dur_ns: u64) {
    crate::trace::http_end(req_id, status as u16, dur_ns);
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_trace_before_fork() {
    crate::trace::before_fork();
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_trace_after_fork(worker_idx: u64) {
    crate::trace::after_fork(worker_idx);
}
