//! pursc runtime: heap cells, reference counting slow paths, strings, printing, entry point.
//! Built once as a static library and linked into every program.
#![allow(static_mut_refs, clippy::missing_safety_doc)]
use std::alloc::{alloc, dealloc, Layout};
use std::collections::HashSet;
use std::io::Write;

const CLASSES: usize = 16;
/// Free list heads per field count. Generated code pops/pushes these inline (see codegen).
#[no_mangle]
pub static mut FREE: [*mut u64; CLASSES] = [std::ptr::null_mut(); CLASSES];
static mut PENDING: Vec<*mut u64> = Vec::new();
static mut STATS: [u64; 3] = [0; 3]; // system allocations, cells allocated, cells freed (runtime paths only)
/// Heap cells made immortal as values of top-level constants.
static mut ROOTS: Vec<*mut u64> = Vec::new();

const CLO: u64 = 0xFFFF;
const STR: u64 = 0xFFFD;
/// Reference count of static data and top-level constants. It never comes down to 1, so these cells are
/// never freed and inc/dec on them need no check.
const IMMORTAL: u32 = 1 << 30;

unsafe fn tag(p: *mut u64) -> u64 { (*p >> 32) & 0xFFFF }

/// Words after the header. A string's count comes from its byte length, so it is not limited to 16 bits.
unsafe fn fields(p: *mut u64) -> usize {
    if tag(p) == STR { 1 + (*p.add(1) as usize).div_ceil(8) } else { (*p >> 48) as usize }
}

/// Indices of the reference-counted fields: a closure's code address and a string's bytes are raw.
unsafe fn children(p: *mut u64) -> std::ops::RangeInclusive<usize> {
    match tag(p) { CLO => 2..=fields(p), STR => 1..=0, _ => 1..=fields(p) }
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
    let q = rt_alloc(tag(p), n as u64);
    std::ptr::copy_nonoverlapping(p.add(1), q.add(1), n);
    for i in children(q) { inc(*q.add(i)) }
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

/// Strings are `[header][byte length][UTF-8 bytes, zero padded]`. String operations borrow their arguments.
unsafe fn bytes<'a>(s: u64) -> &'a [u8] {
    let p = s as *const u64;
    std::slice::from_raw_parts(p.add(2) as *const u8, *p.add(1) as usize)
}

unsafe fn new_str(parts: &[&[u8]]) -> u64 {
    let len: usize = parts.iter().map(|b| b.len()).sum();
    let p = rt_alloc(STR, 1 + len.div_ceil(8) as u64);
    *p.add(1) = len as u64;
    let mut d = p.add(2) as *mut u8;
    for b in parts {
        std::ptr::copy_nonoverlapping(b.as_ptr(), d, b.len());
        d = d.add(b.len());
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C" fn rt_str_append(a: u64, b: u64) -> u64 { new_str(&[bytes(a), bytes(b)]) }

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
pub extern "C" fn rt_print_int(n: i64) -> u64 { let _ = writeln!(std::io::stdout(), "{n}"); 0 }

#[no_mangle]
pub unsafe extern "C" fn rt_print(s: u64) -> u64 {
    let mut out = std::io::stdout();
    let _ = out.write_all(bytes(s)).and_then(|_| out.write_all(b"\n"));
    0
}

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

extern "C" { fn pursc_main() -> u64; }

/// Runs the program on a thread with a large stack (deep non-tail recursion is common in FP).
#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    let t = std::thread::Builder::new().stack_size(1 << 30).spawn(|| unsafe { pursc_main() });
    t.expect("spawn main thread").join().expect("main thread");
    if std::env::var_os("PURSC_STATS").is_some() {
        let (s, imm) = unsafe { (STATS, immortal_cells() as i64) };
        let live = s[1] as i64 - s[2] as i64 - imm;
        eprintln!("[pursc] cells allocated={} freed={} live at exit={live} (immortal {imm}, system allocations {})", s[1], s[2], s[0]);
    }
    0
}
