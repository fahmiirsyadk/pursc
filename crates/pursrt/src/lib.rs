//! pursc runtime: heap cells, reference counting slow paths, printing, entry point.
//! Built once as a static library and linked into every program.
#![allow(static_mut_refs, clippy::missing_safety_doc)]
use std::alloc::{alloc, dealloc, Layout};
use std::io::Write;

const CLASSES: usize = 16;
/// Free list heads per field count. Generated code pops/pushes these inline (see codegen).
#[no_mangle]
pub static mut FREE: [*mut u64; CLASSES] = [std::ptr::null_mut(); CLASSES];
static mut PENDING: Vec<*mut u64> = Vec::new();
static mut STATS: [u64; 3] = [0; 3]; // system allocations, cells allocated, cells freed (runtime paths only)

unsafe fn fields(p: *mut u64) -> usize { (*p >> 48) as usize }

unsafe fn layout(n: usize) -> Layout { Layout::from_size_align_unchecked(8 * (n + 1), 8) }

unsafe fn get(n: usize) -> *mut u64 {
    if n < CLASSES && !FREE[n].is_null() {
        let p = FREE[n];
        FREE[n] = *p.add(1) as *mut u64;
        return p;
    }
    STATS[0] += 1;
    alloc(layout(n)) as *mut u64
}

unsafe fn put(p: *mut u64) {
    STATS[2] += 1;
    let n = fields(p);
    if n < CLASSES { *p.add(1) = FREE[n] as u64; FREE[n] = p } else { dealloc(p as *mut u8, layout(n)) }
}

const CLO: u64 = 0xFFFF;

/// Decrements every pointer field; cells reaching zero are queued (no recursion, so long lists are safe).
/// A closure's first field is its code address, which is not a pointer.
unsafe fn release_children(p: *mut u64) {
    let first = if (*p >> 32) & 0xFFFF == CLO { 2 } else { 1 };
    for i in first..=fields(p) {
        let f = *p.add(i);
        if f & 1 == 0 {
            let rc = f as *mut u32;
            if *rc == 1 { PENDING.push(f as *mut u64) } else { *rc -= 1 }
        }
    }
}

unsafe fn drain() {
    while let Some(c) = PENDING.pop() { release_children(c); put(c); }
}

#[no_mangle]
pub unsafe extern "C" fn rt_alloc(tag: u64, n: u64) -> *mut u64 {
    STATS[1] += 1;
    let p = get(n as usize);
    *p = 1 | tag << 32 | n << 48;
    p
}

#[no_mangle]
pub unsafe extern "C" fn rt_free(p: *mut u64) -> u64 { PENDING.push(p); drain(); 0 }

#[no_mangle]
pub unsafe extern "C" fn rt_free_raw(p: *mut u64) -> u64 { if !p.is_null() { put(p) } 0 }

unsafe fn inc(v: u64) { if v & 1 == 0 { *(v as *mut u32) += 1 } }

unsafe fn dec(v: u64) {
    if v & 1 == 0 {
        let rc = v as *mut u32;
        if *rc == 1 { rt_free(v as *mut u64); } else { *rc -= 1; }
    }
}

/// Calls closure `f` (a cell owned by the caller, whose code takes the environment borrowed and the
/// argument owned) and releases `f` afterwards.
#[no_mangle]
pub unsafe extern "C" fn rt_apply(f: u64, x: u64) -> u64 {
    let code: extern "C" fn(u64, u64) -> u64 = std::mem::transmute(*(f as *const u64).add(1));
    let r = code(f, x);
    dec(f);
    r
}

/// Record cells are `[label, value]` pairs with immediate labels, so release_children skips the labels.
unsafe fn slot(p: *mut u64, label: u64) -> *mut u64 {
    for k in (1..=fields(p)).step_by(2) {
        if *p.add(k) == label { return p.add(k + 1) }
    }
    std::process::abort()
}

/// Owned copy of field `label`.
#[no_mangle]
pub unsafe extern "C" fn rt_select(r: u64, label: u64) -> u64 {
    let v = *slot(r as *mut u64, label);
    inc(v);
    v
}

#[no_mangle]
pub unsafe extern "C" fn rt_copy(r: u64) -> u64 {
    let p = r as *mut u64;
    let n = fields(p);
    let q = rt_alloc((*p >> 32) & 0xFFFF, n as u64);
    for i in 1..=n {
        let v = *p.add(i);
        *q.add(i) = v;
        inc(v);
    }
    q as u64
}

/// Replaces field `label` of the owned record `r` (its old value is released); yields `r`.
#[no_mangle]
pub unsafe extern "C" fn rt_set(r: u64, label: u64, v: u64) -> u64 {
    let s = slot(r as *mut u64, label);
    let old = *s;
    *s = v;
    dec(old);
    r
}

#[no_mangle]
pub extern "C" fn rt_print_int(n: i64) -> u64 { let _ = writeln!(std::io::stdout(), "{n}"); 0 }

#[no_mangle]
pub unsafe extern "C" fn rt_print_str(p: *const u8, len: u64) -> u64 {
    let s = std::slice::from_raw_parts(p, len as usize);
    let mut out = std::io::stdout();
    let _ = out.write_all(s).and_then(|_| out.write_all(b"\n"));
    0
}

extern "C" { fn pursc_main() -> u64; }

/// Runs the program on a thread with a large stack (deep non-tail recursion is common in FP).
#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    let t = std::thread::Builder::new().stack_size(1 << 30).spawn(|| unsafe { pursc_main() });
    t.expect("spawn main thread").join().expect("main thread");
    if std::env::var_os("PURSC_STATS").is_some() {
        let s = unsafe { STATS };
        eprintln!("[pursc] cells allocated={} freed={} live at exit={} (system allocations {})", s[1], s[2], s[1] as i64 - s[2] as i64, s[0]);
    }
    0
}
