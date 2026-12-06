//! pursc runtime: heap cells, reference counting slow paths, entry point, and the language's own foreigns
//! (strings, arrays, numbers, effects, Aff). Built once as a static library and linked into every program.
//! Foreigns that are not part of the language live in `pursrt-ext`, which reaches this one through `abi`.
#![allow(static_mut_refs, clippy::missing_safety_doc)]
extern crate pursrt_ext;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::alloc::{alloc, dealloc, Layout};
use std::collections::HashSet;

mod abi;
mod aff;
mod array;
mod cycle;
mod date;
mod effect;
mod json;
mod lazy;
mod nullable;
mod number;
mod object;
mod record;
mod regex;
mod string;
mod trace;
mod unwind;

#[allow(dead_code)]
mod registry {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../registry.rs"));
}

use registry::*;

const CLASSES: usize = 16;
/// Free list heads per field count. Generated code pops/pushes these inline (see codegen).
#[no_mangle]
pub static mut FREE: [*mut u64; CLASSES] = [std::ptr::null_mut(); CLASSES];
/// Last slot of each record label (by label index), probed before scanning a record (see codegen).
#[no_mangle]
pub static mut HINTS: [u64; 4096] = [0; 4096];
static mut PENDING: Vec<*mut u64> = Vec::new();
static mut STATS: [u64; 3] = [0; 3]; // system allocations, cells allocated, cells freed (runtime paths only)
#[cfg(test)]
thread_local! { static FREED_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) } }
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// STATS and immortal cells when this process became a serving worker, which it reports relative to.
static mut BASE: ([u64; 3], usize) = ([0; 3], 0);
/// Heap cells made immortal as values of top-level constants.
static mut ROOTS: Vec<*mut u64> = Vec::new();
/// Every cell allocated and not yet freed, kept only under `PURSC_STATS=2` so that `report_stats` can list them.
static mut LIVE: Option<HashSet<*mut u64>> = None;

/// Reference count of static data and top-level constants. It never comes down to 1, so these cells are
/// never freed and inc/dec on them need no check.
const IMMORTAL: u32 = 1 << 30;

unsafe fn tag(p: *mut u64) -> u64 { (*p >> 32) & 0xFFFF }

/// Words after the header. A string's count comes from its byte length, so it is not limited to 16 bits.
#[inline(always)]
unsafe fn fields(p: *mut u64) -> usize {
    match tag(p) {
        STR | WSTR | BUF | ARR | STA | OBJ => wide_fields(p),
        _ => (*p >> 48) as usize,
    }
}

/// The cell kinds whose word count is not in the header.
#[cold]
#[inline(never)]
unsafe fn wide_fields(p: *mut u64) -> usize {
    match tag(p) {
        STR | WSTR => 2 + ((1 + (tag(p) == WSTR) as usize) * *p.add(2) as usize).div_ceil(8),
        BUF => 1 + (*p.add(1) as usize).div_ceil(8),
        ARR => 1 + *p.add(1) as usize,
        OBJ => crate::object::cell_words(p),
        _ => 2 + *p.add(2) as usize,
    }
}

/// Indices of the reference-counted fields: a closure's code address and a string's bytes are raw.
#[inline(always)]
unsafe fn children(p: *mut u64) -> std::ops::RangeInclusive<usize> {
    match tag(p) {
        CLO | ARR => 2..=fields(p),
        STR | WSTR | NUM | BUF | BUFV | STA | OBJ => leaf_children(p),
        _ => 1..=fields(p),
    }
}

/// The cell kinds whose counted fields are not the generic `1..=fields`: leaves, and a view, whose only counted
/// field is the buffer it views.
#[cold]
#[inline(never)]
unsafe fn leaf_children(p: *mut u64) -> std::ops::RangeInclusive<usize> {
    match tag(p) { STA => 3..=fields(p), BUFV => 1..=1, OBJ => crate::object::pair_children(p), _ => 1..=0 }
}

unsafe fn immortal(p: *mut u64) -> bool { *(p as *mut u32) >= IMMORTAL / 2 }

unsafe fn layout(n: usize) -> Layout { Layout::from_size_align_unchecked(8 * (n + 1), 8) }

/// Fresh cells of the free-list classes come from a bump chunk, so a net-new cell costs no malloc call.
#[no_mangle]
pub static mut BUMP: [*mut u8; 2] = [std::ptr::null_mut(); 2];
const BUMP_CHUNK: usize = 1 << 20;

unsafe fn get(n: usize) -> *mut u64 {
    if n < CLASSES && !FREE[n].is_null() {
        let p = FREE[n];
        FREE[n] = *p.add(1) as *mut u64;
        return p;
    }
    STATS[0] += 1;
    if n >= CLASSES {
        let p = alloc(layout(n));
        if p.is_null() { std::alloc::handle_alloc_error(layout(n)) }
        trace::alloc_chunk((8 * (n + 1)) as u32, n as u16);
        return p as *mut u64;
    }
    let bytes = 8 * (n.max(1) + 1);
    if (BUMP[1] as usize) - (BUMP[0] as usize) < bytes {
        let l = Layout::from_size_align_unchecked(BUMP_CHUNK, 8);
        let chunk = alloc(l);
        if chunk.is_null() { std::alloc::handle_alloc_error(l) }
        BUMP = [chunk, chunk.add(BUMP_CHUNK)];
        trace::alloc_chunk(BUMP_CHUNK as u32, n as u16);
    }
    let p = BUMP[0];
    BUMP[0] = p.add(bytes);
    p as *mut u64
}

#[inline(always)]
unsafe fn put(p: *mut u64) {
    STATS[2] += 1;
    #[cfg(test)]
    FREED_HERE.with(|c| c.set(c.get() + 1));
    if let Some(live) = LIVE.as_mut() { live.remove(&p); }
    let n = fields(p);
    if n < CLASSES { *p.add(1) = FREE[n] as u64; FREE[n] = p } else { dealloc(p as *mut u8, layout(n)) }
}

/// Decrements every pointer field; cells reaching zero are queued (no recursion, so long lists are safe).
#[inline(always)]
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
pub unsafe extern "C-unwind" fn rt_alloc(tag: u64, n: u64) -> *mut u64 {
    STATS[1] += 1;
    let p = get(n as usize);
    *p = 1 | tag << 32 | (n & 0xFFFF) << 48;
    if let Some(live) = LIVE.as_mut() { live.insert(p); }
    p
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_free(p: *mut u64) -> u64 {
    release_children(p);
    put(p);
    if !PENDING.is_empty() { drain(); }
    0
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_free_raw(p: *mut u64) -> u64 { if !p.is_null() { put(p) } 0 }

unsafe fn inc(v: u64) { if v & 1 == 0 { *(v as *mut u32) += 1 } }

unsafe fn dec(v: u64) {
    if v & 1 == 0 {
        let rc = v as *mut u32;
        if *rc == 1 { rt_free(v as *mut u64); } else { *rc -= 1; }
    }
}

/// Makes the value of a top-level constant immortal. It owns the reference it is given.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_immortal(v: u64) -> u64 {
    let p = v as *mut u64;
    if v & 1 == 0 && !immortal(p) { *(p as *mut u32) = IMMORTAL; ROOTS.push(p); }
    0
}

/// Calls closure `f` (a cell owned by the caller, whose code takes the environment borrowed and the
/// argument owned) and releases `f` afterwards.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_apply(f: u64, x: u64) -> u64 {
    let code: extern "C-unwind" fn(u64, u64) -> u64 = std::mem::transmute(*(f as *const u64).add(1));
    let _f = aff::Own(f);
    code(f, x)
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
pub unsafe extern "C-unwind" fn rt_copy(r: u64) -> u64 {
    let p = r as *mut u64;
    if *(p as *mut u32) == 1 { return r }
    *(p as *mut u32) -= 1;
    let n = fields(p);
    let q = rt_alloc(tag(p), n as u64);
    std::ptr::copy_nonoverlapping(p.add(1), q.add(1), n);
    for i in children(q) { inc(*q.add(i)) }
    q as u64
}

/// `Effect a` is a closure that runs when applied to `unit`. These build the effects of `Effect`'s
/// foreign imports; their code receives the closure (borrowed) and `unit`.
const UNIT: u64 = 1;
const TRUE: u64 = 3;
const FALSE: u64 = 1;

const fn imm(n: i64) -> u64 { ((n << 1) | 1) as u64 }

/// Heap cells kept alive by top-level constants: the roots and what they reach.
unsafe fn immortal_cells() -> HashSet<*mut u64> {
    let mut seen: HashSet<*mut u64> = ROOTS.iter().copied().collect();
    let mut stack = ROOTS.clone();
    while let Some(p) = stack.pop() {
        for i in children(p) {
            let f = *p.add(i) as *mut u64;
            if f as u64 & 1 == 0 && !immortal(f) && seen.insert(f) { stack.push(f) }
        }
    }
    seen
}

/// Starts counting from here: a forked worker reports only the cells it allocates and frees itself.
pub unsafe fn stats_from_here() {
    BASE = (STATS, immortal_cells().len());
    trace::on_fork();
}

/// With `PURSC_STATS` set, reports this process's cells (allocated, freed, live at exit) tagged with its pid.
/// With `PURSC_STATS=2`, every live cell that is not immortal follows, one line each.
pub unsafe fn report_stats() {
    use std::io::Write;
    trace::finish();
    let Some(mode) = std::env::var_os("PURSC_STATS") else { return };
    #[cfg(not(test))]
    if pursc_inline_alloc != 0 {
        let _ = writeln!(std::io::stderr(), "[pursc] pid={} PURSC_STATS needs a --checked build: this build allocates and frees most cells inline, uncounted", std::process::id());
        return;
    }
    cycle::finish();
    let (base, imm0) = BASE;
    let s = [STATS[0] - base[0], STATS[1] - base[1], STATS[2] - base[2]];
    let shared = immortal_cells();
    let imm = shared.len() as i64 - imm0 as i64;
    let live = s[1] as i64 - s[2] as i64 - imm;
    let mut out = format!("[pursc] pid={} cells allocated={} freed={} live at exit={live} (immortal {imm}, system allocations {}, caught throws {})\n", std::process::id(), s[1], s[2], s[0], effect::CAUGHT);
    if mode == "2" { out += &live_cells(&shared) }
    let _ = std::io::stderr().write_all(out.as_bytes());
}

/// One line per live cell that is not immortal, sorted by address: its summary, then its words.
unsafe fn live_cells(shared: &HashSet<*mut u64>) -> String {
    let Some(live) = LIVE.as_ref() else { return String::new() };
    let mut cells: Vec<*mut u64> = live.iter().copied().filter(|p| !immortal(*p) && !shared.contains(p)).collect();
    cells.sort();
    let mut out = String::new();
    for p in cells {
        out += &format!("[pursc] live {}", summary(p));
        if !matches!(tag(p), STR | WSTR | NUM) {
            let words: Vec<String> = (1..=fields(p)).map(|i| word(*p.add(i))).collect();
            out += &format!(" [{}]", words.join(", "));
        }
        out.push('\n');
    }
    out
}

/// A word of a live cell: an immediate, a live cell (its summary), or a raw word such as a code address.
unsafe fn word(v: u64) -> String {
    if v & 1 == 1 { return format!("imm {}", v as i64 >> 1) }
    let p = v as *mut u64;
    if LIVE.as_ref().is_some_and(|live| live.contains(&p)) { summary(p) } else { format!("raw {v:#x}") }
}

/// A cell's address, tag name, reference count and size, with the value of a string or a Number.
unsafe fn summary(p: *mut u64) -> String {
    let t = tag(p);
    let name = TAGS.iter().find(|(_, v)| *v == t).map_or(format!("tag {t:#x}"), |(n, _)| n.to_string());
    let rc = if immortal(p) { "immortal".to_string() } else { (*(p as *const u32)).to_string() };
    let value = match t {
        STR | WSTR => format!(" {:?}", string::text(p as u64)),
        NUM => format!(" {}", f64::from_bits(*p.add(1))),
        _ => String::new(),
    };
    format!("{:#x} {name} rc={rc} fields={}{value}", p as u64, fields(p))
}

#[cfg(not(test))]
extern "C-unwind" { fn pursc_main() -> u64; }

// Set by the compiler: 1 when generated code uses the free lists directly (every build but `--checked`),
// so the runtime's counters miss most allocations and frees.
#[cfg(not(test))]
extern "C" { static pursc_inline_alloc: u8; }

#[cfg(not(test))]
const MIN_STACK: usize = 8 << 20;

/// A clear message when the program thread runs off its stack. The runtime defines `main` itself, so Rust's own
/// handler is never installed: a guard-page hit would be a bare segfault.
#[cfg(not(test))]
mod overflow {
    static mut LOW: usize = 0;
    static mut MSG: &[u8] = b"";

    /// Records the calling thread's stack and gives it an alternate stack for the handler.
    pub unsafe fn watch(size: usize) {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 { return }
        let (mut addr, mut len) = (std::ptr::null_mut(), 0);
        libc::pthread_attr_getstack(&attr, &mut addr, &mut len);
        libc::pthread_attr_destroy(&mut attr);
        LOW = addr as usize;
        MSG = format!("[pursc] stack overflow: the program used its whole {} MiB stack; set PURSC_STACK_SIZE to raise it\n", size >> 20).leak().as_bytes();
        let alt = 64 << 10;
        let sp = libc::mmap(std::ptr::null_mut(), alt, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
        if sp == libc::MAP_FAILED { return }
        let st = libc::stack_t { ss_sp: sp, ss_flags: 0, ss_size: alt };
        libc::sigaltstack(&st, std::ptr::null_mut());
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handler as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGSEGV, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGBUS, &sa, std::ptr::null_mut());
    }

    /// A fault within 1 MiB below the stack (its guard pages, or a frame that stepped past them) is an overflow:
    /// say so and abort. Any other fault gets the default action when the instruction runs again.
    unsafe extern "C" fn handler(sig: i32, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
        let at = (*info).si_addr() as usize;
        if LOW != 0 && at < LOW + 4096 && at + (1 << 20) >= LOW {
            libc::write(2, MSG.as_ptr() as *const libc::c_void, MSG.len());
            libc::signal(libc::SIGABRT, libc::SIG_DFL);
            libc::abort();
        }
        libc::signal(sig, libc::SIG_DFL);
    }
}

/// A stack size in bytes, with an optional `k`, `m` or `g` suffix.
#[cfg(not(test))]
fn stack_size(s: &str) -> Option<usize> {
    let s = s.trim().to_ascii_lowercase();
    let (n, shift) = match s.strip_suffix(['k', 'm', 'g']) {
        Some(n) => (n, match s.as_bytes()[s.len() - 1] { b'k' => 10, b'm' => 20, _ => 30 }),
        None => (s.as_str(), 0),
    };
    n.trim().parse::<usize>().ok().and_then(|n| n.checked_shl(shift)).filter(|&n| n >= 64 << 10)
}

/// Runs the program on a thread with a large stack (deep non-tail recursion is common in FP): 1 GiB unless
/// `PURSC_STACK_SIZE` says otherwise, and smaller when the system refuses to reserve that much.
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    unsafe { trace::init() };
    if std::env::var_os("PURSC_STATS").is_some_and(|v| v == "2") { unsafe { LIVE = Some(HashSet::new()) } }
    let mut size = std::env::var("PURSC_STACK_SIZE").ok().and_then(|s| stack_size(&s)).unwrap_or(1 << 30);
    let t = loop {
        match std::thread::Builder::new().stack_size(size).spawn(move || unsafe { overflow::watch(size); pursc_main(); aff::drive() }) {
            Ok(t) => break t,
            Err(e) if size > MIN_STACK => {
                eprintln!("[pursc] cannot reserve a {} MiB stack ({e}); trying {} MiB", size >> 20, (size / 4).max(MIN_STACK) >> 20);
                size = (size / 4).max(MIN_STACK);
            }
            Err(e) => { eprintln!("[pursc] cannot start the program thread: {e}"); std::process::exit(1) }
        }
    };
    t.join().expect("main thread");
    unsafe { report_stats() };
    0
}
