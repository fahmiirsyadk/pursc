//! The core runtime's C ABI, declared here so that this crate needs no Rust dependency on it: the linker
//! resolves these against `libpursrt.a`.
use std::future::Future;
use std::pin::Pin;

extern "C-unwind" {
    pub fn rt_alloc(tag: u64, n: u64) -> *mut u64;
    pub fn rt_apply(f: u64, x: u64) -> u64;
    pub fn rt_apply2(f: u64, x: u64, y: u64) -> u64;
    pub fn rt_cycle_store(cell: u64, v: u64) -> u64;
    pub fn rt_record_get(name: u64, r: u64, table: u64) -> u64;
    pub fn rt_inc(v: u64);
    pub fn rt_dec(v: u64);
    pub fn rt_tag(p: *mut u64) -> u64;
    pub fn rt_fields(p: *mut u64) -> u64;
    pub fn rt_field(r: u64, label: u64) -> u64;
    pub fn rt_elems(a: u64) -> *const u64;
    pub fn rt_arr_len(a: u64) -> u64;
    pub fn rt_new_str(p: *const u8, n: u64) -> u64;
    pub fn rt_utf8(s: u64, len: *mut u64) -> *mut u8;
    pub fn rt_free_bytes(p: *mut u8, n: u64);
    pub fn rt_effect(code: extern "C-unwind" fn(u64, u64) -> u64, caps: *const u64, n: u64) -> u64;
    pub fn rt_cap(f: u64, i: u64) -> u64;
    pub fn rt_uncaught(p: *const u8, n: u64) -> !;
    pub fn rt_throw(p: *const u8, n: u64) -> !;
    pub fn rt_stats_from_here();
    pub fn rt_report_stats();
    pub fn rt_loop_started() -> u64;
    pub fn rt_spawn(fut: *mut u8);
    pub fn rt_block_on(fut: *mut u8);
    pub fn rt_obj_new(pairs: *const u64, n_pairs: u64) -> u64;
    pub fn rt_obj_get(obj: u64, k: u64) -> u64;
    pub fn rt_try_apply(f: u64, x: u64, out: *mut u64) -> u64;
    pub fn rt_trace_enabled() -> u64;
    pub fn rt_trace_http_start(req_id: u64, method: *const u8, method_len: u64, path: *const u8, path_len: u64, is_async: u64);
    pub fn rt_trace_http_end(req_id: u64, status: u64, dur_ns: u64);
    pub fn rt_trace_before_fork();
    pub fn rt_trace_after_fork(worker_idx: u64);
    pub fn rt_immortal(v: u64) -> u64;
    pub fn rt_set_exit_code(code: i64);
    pub fn rt_exit_code() -> i64;
    pub fn rt_uptime() -> f64;
}

/// Runs `fut` on the runtime's event loop, which the program does not leave while it is pending.
pub(crate) fn spawn(fut: impl Future<Output = ()> + 'static) { unsafe { rt_spawn(boxed(fut)) } }

/// Runs `fut` on the runtime's event loop, driving every spawned task meanwhile.
pub(crate) fn block_on(fut: impl Future<Output = ()> + 'static) { unsafe { rt_block_on(boxed(fut)) } }

pub(crate) fn started() -> bool { unsafe { rt_loop_started() != 0 } }

fn boxed(fut: impl Future<Output = ()> + 'static) -> *mut u8 {
    let b: Pin<Box<dyn Future<Output = ()>>> = Box::pin(fut);
    Box::into_raw(Box::new(b)) as *mut u8
}
