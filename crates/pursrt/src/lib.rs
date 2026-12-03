//! pursc runtime: heap cells, reference counting slow paths, strings, printing, entry point.
//! Built once as a static library and linked into every program.
#![allow(static_mut_refs, clippy::missing_safety_doc)]
use std::alloc::{alloc, dealloc, Layout};
use std::collections::HashSet;
use std::io::Write;

mod aff;
mod http;

const CLASSES: usize = 16;
/// Tags of record cells (`[label, value]` pairs) and boxed Numbers (one raw field, the f64 bits).
pub const REC: u64 = 0xFFFE;
const NUM: u64 = 0xFFD0;
/// Free list heads per field count. Generated code pops/pushes these inline (see codegen).
#[no_mangle]
pub static mut FREE: [*mut u64; CLASSES] = [std::ptr::null_mut(); CLASSES];
/// Last slot of each record label (by label index), probed before scanning a record (see codegen).
#[no_mangle]
pub static mut HINTS: [u64; 4096] = [0; 4096];
static mut PENDING: Vec<*mut u64> = Vec::new();
static mut STATS: [u64; 3] = [0; 3]; // system allocations, cells allocated, cells freed (runtime paths only)
/// STATS and immortal cells when this process became a serving worker, which it reports relative to.
static mut BASE: ([u64; 3], usize) = ([0; 3], 0);
/// Heap cells made immortal as values of top-level constants.
static mut ROOTS: Vec<*mut u64> = Vec::new();

const CLO: u64 = 0xFFFF;
const STR: u64 = 0xFFFD;
const ARR: u64 = 0xFFFC;
/// Reference count of static data and top-level constants. It never comes down to 1, so these cells are
/// never freed and inc/dec on them need no check.
const IMMORTAL: u32 = 1 << 30;

unsafe fn tag(p: *mut u64) -> u64 { (*p >> 32) & 0xFFFF }

/// Words after the header. A string's count comes from its byte length, so it is not limited to 16 bits.
unsafe fn fields(p: *mut u64) -> usize {
    match tag(p) {
        STR => 2 + (*p.add(2) as usize).div_ceil(8),
        ARR => 1 + *p.add(1) as usize,
        _ => (*p >> 48) as usize,
    }
}

/// Indices of the reference-counted fields: a closure's code address and a string's bytes are raw.
unsafe fn children(p: *mut u64) -> std::ops::RangeInclusive<usize> {
    match tag(p) { CLO | ARR => 2..=fields(p), STR | NUM => 1..=0, _ => 1..=fields(p) }
}

unsafe fn immortal(p: *mut u64) -> bool { *(p as *mut u32) >= IMMORTAL / 2 }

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

/// Decrements every pointer field; cells reaching zero are queued (no recursion, so long lists are safe).
unsafe fn release_children(p: *mut u64) {
    for i in children(p) {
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
    *p = 1 | tag << 32 | (n & 0xFFFF) << 48;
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

/// Makes the value of a top-level constant immortal. It owns the reference it is given.
#[no_mangle]
pub unsafe extern "C" fn rt_immortal(v: u64) -> u64 {
    let p = v as *mut u64;
    if v & 1 == 0 && !immortal(p) { *(p as *mut u32) = IMMORTAL; ROOTS.push(p); }
    0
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

/// The value of `label` in record `r`, which is borrowed.
pub unsafe fn field(r: u64, label: u64) -> u64 {
    let p = r as *mut u64;
    let pairs = std::slice::from_raw_parts(p.add(1), fields(p));
    pairs.chunks_exact(2).find(|c| c[0] == label).map(|c| c[1]).expect("record field")
}

/// Record cells are `[label, value]` pairs with immediate labels, so release_children skips the labels.
/// A record about to be updated: the record itself when unique, otherwise a copy (`r` is consumed).
#[no_mangle]
pub unsafe extern "C" fn rt_copy(r: u64) -> u64 {
    let p = r as *mut u64;
    if *(p as *mut u32) == 1 { return r }
    *(p as *mut u32) -= 1;
    let n = fields(p);
    let q = rt_alloc(tag(p), n as u64);
    std::ptr::copy_nonoverlapping(p.add(1), q.add(1), n);
    for i in children(q) { inc(*q.add(i)) }
    q as u64
}

/// Strings are `[header][byte length][capacity][UTF-8 bytes, zero padded]`. Comparisons and shows borrow
/// their arguments; `rt_str_append` consumes its left one.
unsafe fn bytes<'a>(s: u64) -> &'a [u8] {
    let p = s as *const u64;
    std::slice::from_raw_parts(p.add(3) as *const u8, *p.add(1) as usize)
}

unsafe fn new_str(parts: &[&[u8]]) -> u64 {
    let len: usize = parts.iter().map(|b| b.len()).sum();
    let p = str_cells(len);
    *p.add(1) = len as u64;
    let mut d = p.add(3) as *mut u8;
    for b in parts {
        std::ptr::copy_nonoverlapping(b.as_ptr(), d, b.len());
        d = d.add(b.len());
    }
    p as u64
}

unsafe fn str_cells(cap: usize) -> *mut u64 {
    let p = rt_alloc(STR, 2 + cap.div_ceil(8) as u64);
    *p.add(2) = cap as u64;
    p
}

/// `a <> b`. A unique left string with room is extended in place; otherwise the result gets double the
/// room when `a` is unique, so repeated appends to one string are amortized linear.
#[no_mangle]
pub unsafe extern "C" fn rt_str_append(a: u64, b: u64) -> u64 {
    let (la, lb) = (bytes(a).len(), bytes(b).len());
    let n = la + lb;
    let p = a as *mut u64;
    let unique = *(p as *mut u32) == 1;
    if unique && a != b && *p.add(2) as usize >= n {
        std::ptr::copy_nonoverlapping(bytes(b).as_ptr(), (p.add(3) as *mut u8).add(la), lb);
        *p.add(1) = n as u64;
        return a;
    }
    let q = str_cells(if unique { 2 * n } else { n });
    *q.add(1) = n as u64;
    let d = q.add(3) as *mut u8;
    std::ptr::copy_nonoverlapping(bytes(a).as_ptr(), d, la);
    std::ptr::copy_nonoverlapping(bytes(b).as_ptr(), d.add(la), lb);
    dec(a);
    q as u64
}

/// Arrays are `[header][length, raw][elements...]`. Callbacks take their function borrowed.
pub unsafe fn elems<'a>(a: u64) -> &'a [u64] {
    std::slice::from_raw_parts((a as *const u64).add(2), *(a as *const u64).add(1) as usize)
}

unsafe fn new_arr(n: usize) -> *mut u64 {
    let p = rt_alloc(ARR, 1 + n as u64);
    *p.add(1) = n as u64;
    p
}

/// `f x`, with `f` and `x` borrowed; the result is owned.
unsafe fn apply1(f: u64, x: u64) -> u64 { inc(f); inc(x); rt_apply(f, x) }

/// `f x y`, with `f`, `x` and `y` borrowed; the result is owned.
unsafe fn apply2(f: u64, x: u64, y: u64) -> u64 { let g = apply1(f, x); inc(y); rt_apply(g, y) }

#[no_mangle]
pub unsafe extern "C" fn rt_arr_map(f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let p = new_arr(es.len());
    for (i, &x) in es.iter().enumerate() { *p.add(2 + i) = apply1(f, x) }
    p as u64
}

#[no_mangle]
pub unsafe extern "C" fn rt_arr_bind(xs: u64, f: u64) -> u64 {
    let parts: Vec<u64> = elems(xs).iter().map(|&x| apply1(f, x)).collect();
    let p = new_arr(parts.iter().map(|&q| elems(q).len()).sum());
    let mut k = 0;
    for q in parts {
        for &y in elems(q) { inc(y); *p.add(2 + k) = y; k += 1 }
        dec(q);
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C" fn rt_arr_concat(a: u64, b: u64) -> u64 {
    let (xs, ys) = (elems(a), elems(b));
    let p = new_arr(xs.len() + ys.len());
    for (i, &x) in xs.iter().chain(ys).enumerate() { inc(x); *p.add(2 + i) = x }
    p as u64
}

/// Joins the shown elements as `[a,b,c]`, as Prelude's `showArrayImpl` does.
#[no_mangle]
pub unsafe extern "C" fn rt_show_arr(f: u64, xs: u64) -> u64 {
    let mut out = vec![b'['];
    for (i, &x) in elems(xs).iter().enumerate() {
        if i > 0 { out.push(b',') }
        let s = apply1(f, x);
        out.extend(bytes(s));
        dec(s);
    }
    out.push(b']');
    new_str(&[&out])
}

/// Boolean immediate.
#[no_mangle]
pub unsafe extern "C" fn rt_arr_eq(f: u64, a: u64, b: u64) -> u64 {
    let (xs, ys) = (elems(a), elems(b));
    if xs.len() == ys.len() && xs.iter().zip(ys).all(|(&x, &y)| apply2(f, x, y) == TRUE) { TRUE } else { FALSE }
}

/// Int in the Prelude's delta convention (`compare 0 delta`): the first nonzero element delta decides,
/// then the longer array is smaller.
#[no_mangle]
pub unsafe extern "C" fn rt_arr_ord(f: u64, a: u64, b: u64) -> u64 {
    let (xs, ys) = (elems(a), elems(b));
    for (&x, &y) in xs.iter().zip(ys) {
        let r = apply2(f, x, y);
        if r != imm(0) { return r }
    }
    imm(-(xs.len().cmp(&ys.len()) as i64))
}

/// Boolean immediate.
#[no_mangle]
pub unsafe extern "C" fn rt_str_eq(a: u64, b: u64) -> u64 { if bytes(a) == bytes(b) { 3 } else { 1 } }

/// -1, 0 or 1 by UTF-8 byte order, which is code point order.
#[no_mangle]
pub unsafe extern "C" fn rt_str_cmp(a: u64, b: u64) -> i64 { bytes(a).cmp(bytes(b)) as i64 }

#[no_mangle]
pub unsafe extern "C" fn rt_show_int(n: i64) -> u64 { new_str(&[(n >> 1).to_string().as_bytes()]) }

/// Escapes as Prelude's `showStringImpl`: named escapes, other control characters in decimal,
/// followed by `\&` when a digit comes next.
#[no_mangle]
pub unsafe extern "C" fn rt_show_str(s: u64) -> u64 {
    let b = bytes(s);
    let mut out = vec![b'"'];
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'"' | b'\\' => out.extend([b'\\', c]),
            7 => out.extend(b"\\a"),
            8 => out.extend(b"\\b"),
            12 => out.extend(b"\\f"),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            11 => out.extend(b"\\v"),
            0..=31 | 127 => {
                out.push(b'\\');
                out.extend(c.to_string().as_bytes());
                if b.get(i + 1).is_some_and(u8::is_ascii_digit) { out.extend(b"\\&") }
            }
            _ => out.push(c),
        }
    }
    out.push(b'"');
    new_str(&[&out])
}


#[no_mangle]
pub unsafe extern "C" fn rt_print(s: u64) -> u64 {
    let mut out = std::io::stdout();
    let _ = out.write_all(bytes(s)).and_then(|_| out.write_all(b"\n"));
    0
}

/// `Effect a` is a closure that runs when applied to `unit`. These build the effects of `Effect`'s
/// foreign imports; their code receives the closure (borrowed) and `unit`.
const UNIT: u64 = 1;
const TRUE: u64 = 3;
const FALSE: u64 = 1;

const fn imm(n: i64) -> u64 { ((n << 1) | 1) as u64 }

unsafe fn effect(code: extern "C" fn(u64, u64) -> u64, caps: &[u64]) -> u64 {
    let p = rt_alloc(CLO, 1 + caps.len() as u64);
    *p.add(1) = code as usize as u64;
    for (i, &c) in caps.iter().enumerate() { inc(c); *p.add(2 + i) = c; }
    p as u64
}

unsafe fn cap(f: u64, i: usize) -> u64 { *(f as *const u64).add(2 + i) }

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

/// Heap cells kept alive by top-level constants: the roots and what they reach.
unsafe fn immortal_cells() -> usize {
    let mut seen: HashSet<*mut u64> = ROOTS.iter().copied().collect();
    let mut stack = ROOTS.clone();
    while let Some(p) = stack.pop() {
        for i in children(p) {
            let f = *p.add(i) as *mut u64;
            if f as u64 & 1 == 0 && !immortal(f) && seen.insert(f) { stack.push(f) }
        }
    }
    seen.len()
}

/// Starts counting from here: a forked worker reports only the cells it allocates and frees itself.
pub unsafe fn stats_from_here() { BASE = (STATS, immortal_cells()) }

/// With `PURSC_STATS` set, reports this process's cells (allocated, freed, live at exit) tagged with its pid.
pub unsafe fn report_stats() {
    if std::env::var_os("PURSC_STATS").is_none() { return }
    let (base, imm0) = BASE;
    let s = [STATS[0] - base[0], STATS[1] - base[1], STATS[2] - base[2]];
    let imm = immortal_cells() as i64 - imm0 as i64;
    let live = s[1] as i64 - s[2] as i64 - imm;
    eprintln!("[pursc] pid={} cells allocated={} freed={} live at exit={live} (immortal {imm}, system allocations {})", std::process::id(), s[1], s[2], s[0]);
}

extern "C" { fn pursc_main() -> u64; }

/// Runs the program on a thread with a large stack (deep non-tail recursion is common in FP).
#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    let t = std::thread::Builder::new().stack_size(1 << 30).spawn(|| unsafe { pursc_main(); aff::drive() });
    t.expect("spawn main thread").join().expect("main thread");
    unsafe { report_stats() };
    0
}
