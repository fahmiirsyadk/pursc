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
mod wire;

#[allow(dead_code)]
mod registry {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../registry.rs"));
}

use registry::*;

const CLASSES: usize = 16;
#[no_mangle]
pub static mut FREE: [*mut u64; CLASSES] = [std::ptr::null_mut(); CLASSES];
#[no_mangle]
pub static mut HINTS: [u64; 4096] = [0; 4096];
static mut PENDING: Vec<*mut u64> = Vec::new();
/// Cells taken from system memory, allocated, freed, and reused in place (`rt_count_reuse`).
static mut STATS: [u64; 4] = [0; 4];
#[cfg(test)]
thread_local! { static FREED_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) } }
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static mut BASE: ([u64; 4], usize) = ([0; 4], 0);
static mut ROOTS: Vec<*mut u64> = Vec::new();
static mut LIVE: Option<HashSet<*mut u64>> = None;

/// Threshold above which cells are treated as immortal static/top-level roots.
const IMMORTAL: u32 = 1 << 30;

unsafe fn tag(p: *mut u64) -> u64 { (*p >> 32) & 0xFFFF }

/// Words after the header (strings store byte length separately so they aren't limited to 16 bits).
#[inline(always)]
unsafe fn fields(p: *mut u64) -> usize {
    match tag(p) {
        STR => 2 + (*p.add(2) as usize).div_ceil(8),
        WSTR => 2 + (2 * *p.add(2) as usize).div_ceil(8),
        ARR => 1 + *p.add(1) as usize,
        BUF | STA | OBJ => wide_fields(p),
        _ => (*p >> 48) as usize,
    }
}

#[cold]
#[inline(never)]
unsafe fn wide_fields(p: *mut u64) -> usize {
    match tag(p) {
        BUF => 1 + (*p.add(1) as usize).div_ceil(8),
        OBJ => crate::object::cell_words(p),
        _ => 2 + *p.add(2) as usize,
    }
}

/// Reference-counted word range (`CLO`/`ARR` skip raw word 1, `CLO2` raw words 1 and 2; leaf/special kinds use `leaf_children`).
#[inline(always)]
unsafe fn children(p: *mut u64) -> std::ops::RangeInclusive<usize> {
    match tag(p) {
        CLO | ARR => 2..=fields(p),
        CLO2 => 3..=fields(p),
        STR | WSTR | NUM | BUF => 1..=0,
        BUFV | STA | OBJ => leaf_children(p),
        _ => 1..=fields(p),
    }
}

#[cold]
#[inline(never)]
unsafe fn leaf_children(p: *mut u64) -> std::ops::RangeInclusive<usize> {
    match tag(p) { STA => 3..=fields(p), BUFV => 1..=1, OBJ => crate::object::pair_children(p), _ => 1..=0 }
}

unsafe fn immortal(p: *mut u64) -> bool { *(p as *mut u32) >= IMMORTAL / 2 }

unsafe fn layout(n: usize) -> Layout { Layout::from_size_align_unchecked(8 * (n + 1), 8) }

#[no_mangle]
pub static mut BUMP: [*mut u8; 2] = [std::ptr::null_mut(); 2];
const BUMP_CHUNK: usize = 1 << 20;
const TRIM_INTERVAL: usize = 65_536;
const DEFAULT_KEEP_CHUNKS: usize = 4;
#[repr(C)]
struct ChunkHdr {
    used: usize,
    freed: usize,
    dead: u8,
}
const CHUNK_HDR_BYTES: usize = 32;
const _: () = assert!(CHUNK_HDR_BYTES >= std::mem::size_of::<ChunkHdr>() && CHUNK_HDR_BYTES % 8 == 0);
static mut BUMP_BASE: *mut u8 = std::ptr::null_mut();
static mut CHUNKS: Vec<*mut u8> = Vec::new();
static mut FREED_SINCE_TRIM: usize = 0;
static mut TRIM_NEXT: usize = TRIM_INTERVAL;
static mut KEEP_CHUNKS: Option<usize> = None;

#[inline(always)]
unsafe fn bump_layout() -> Layout {
    Layout::from_size_align_unchecked(BUMP_CHUNK, BUMP_CHUNK)
}

unsafe fn keep_chunks() -> usize {
    *KEEP_CHUNKS.get_or_insert_with(|| {
        std::env::var("PURSC_KEEP_CHUNKS").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(DEFAULT_KEEP_CHUNKS)
    })
}

#[inline(always)]
unsafe fn maybe_trim() {
    if FREED_SINCE_TRIM >= TRIM_NEXT {
        FREED_SINCE_TRIM = 0;
        if CHUNKS.len() > keep_chunks() {
            trim_heaps();
        } else {
            TRIM_NEXT = TRIM_INTERVAL;
        }
    }
}

#[cold]
#[inline(never)]
pub(crate) unsafe fn trim_heaps() -> usize {
    let keep = keep_chunks();
    if CHUNKS.len() <= keep {
        TRIM_NEXT = TRIM_INTERVAL;
        return 0;
    }
    for &base in &CHUNKS {
        let hdr = base as *mut ChunkHdr;
        (*hdr).freed = 0;
        (*hdr).dead = 0;
    }
    let mut scanned = 0usize;
    for (n, &head) in FREE.iter().enumerate() {
        let cell_bytes = 8 * (n.max(1) + 1);
        let mut p = head;
        while !p.is_null() {
            scanned += 1;
            let hdr = ((p as usize) & !(BUMP_CHUNK - 1)) as *mut ChunkHdr;
            (*hdr).freed += cell_bytes;
            p = *p.add(1) as *mut u64;
        }
    }
    let max_drop = CHUNKS.len() - keep;
    let mut dropped = 0usize;
    for &base in &CHUNKS {
        if dropped == max_drop { break; }
        let hdr = base as *mut ChunkHdr;
        if (*hdr).freed == (*hdr).used {
            (*hdr).dead = 1;
            dropped += 1;
        }
    }
    if dropped == 0 {
        // Back off when retired chunks hold live data so large steady-state heaps don't re-scan every 64k frees.
        TRIM_NEXT = TRIM_INTERVAL.max(TRIM_NEXT.saturating_mul(2)).max(scanned.saturating_mul(2)).min(BUMP_CHUNK);
        return 0;
    }
    let mut unlinked = 0usize;
    for slot in &mut FREE {
        let mut link: *mut *mut u64 = slot;
        while !(*link).is_null() {
            let p = *link;
            let next = *p.add(1) as *mut u64;
            let hdr = ((p as usize) & !(BUMP_CHUNK - 1)) as *const ChunkHdr;
            if (*hdr).dead != 0 {
                unlinked += 1;
                *link = next;
            } else {
                link = p.add(1) as *mut *mut u64;
            }
        }
    }
    let l = bump_layout();
    CHUNKS.retain(|&base| {
        if (*(base as *const ChunkHdr)).dead != 0 {
            dealloc(base, l);
            false
        } else {
            true
        }
    });
    let remaining = scanned.saturating_sub(unlinked);
    TRIM_NEXT = TRIM_INTERVAL.max(remaining.saturating_mul(2));
    dropped
}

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
        if !BUMP_BASE.is_null() {
            let used = (BUMP[0] as usize) - (BUMP_BASE as usize) - CHUNK_HDR_BYTES;
            if used > 0 {
                (*(BUMP_BASE as *mut ChunkHdr)).used = used;
                CHUNKS.push(BUMP_BASE);
            }
        }
        let l = bump_layout();
        let chunk = alloc(l);
        if chunk.is_null() { std::alloc::handle_alloc_error(l) }
        *(chunk as *mut ChunkHdr) = ChunkHdr { used: 0, freed: 0, dead: 0 };
        BUMP_BASE = chunk;
        BUMP = [chunk.add(CHUNK_HDR_BYTES), chunk.add(BUMP_CHUNK)];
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
    if n < CLASSES {
        *p.add(1) = FREE[n] as u64;
        FREE[n] = p;
        FREED_SINCE_TRIM += 1;
    } else {
        dealloc(p as *mut u8, layout(n))
    }
}

#[inline(always)]
unsafe fn is_leaf(p: *mut u64) -> bool { matches!(tag(p), STR | WSTR | NUM | BUF) }

#[inline(always)]
unsafe fn release_word(f: u64) {
    if f & 1 == 0 {
        let rc = f as *mut u32;
        if *rc == 1 {
            let c = f as *mut u64;
            if is_leaf(c) { put(c) } else { PENDING.push(c) }
        } else {
            *rc -= 1;
        }
    }
}

#[inline(always)]
unsafe fn release_children(p: *mut u64) {
    if tag(p) == ARR {
        let n = *p.add(1) as usize;
        for i in 2..2 + n { release_word(*p.add(i)); }
        return;
    }
    let mask = raw_mask(p);
    for i in children(p) {
        if skip_child(p, mask, i) { continue }
        release_word(*p.add(i));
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
    if !is_leaf(p) { release_children(p) }
    put(p);
    if !PENDING.is_empty() { drain(); }
    maybe_trim();
    0
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_free_raw(p: *mut u64) -> u64 {
    if !p.is_null() {
        put(p);
        maybe_trim();
    }
    0
}

unsafe fn inc(v: u64) { if v & 1 == 0 { *(v as *mut u32) += 1 } }

unsafe fn dec(v: u64) {
    if v & 1 == 0 {
        let rc = v as *mut u32;
        if *rc == 1 { rt_free(v as *mut u64); } else { *rc -= 1; }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_immortal(v: u64) -> u64 {
    let p = v as *mut u64;
    if v & 1 == 0 && !immortal(p) { *(p as *mut u32) = IMMORTAL; ROOTS.push(p); }
    0
}

/// Calls closure `f` (owned by the caller; code borrows `f` and consumes `x`) and releases `f` afterwards.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_apply(f: u64, x: u64) -> u64 {
    let code: extern "C-unwind" fn(u64, u64) -> u64 = std::mem::transmute(*(f as *const u64).add(1));
    let _f = aff::Own(f);
    code(f, x)
}

/// Calls closure `f` with `x` and then the result with `y` (all owned by the caller). A `CLO2` closure takes both
/// at once, which skips building the partial application in between.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_apply2(f: u64, x: u64, y: u64) -> u64 {
    if tag(f as *mut u64) == CLO2 {
        let code: extern "C-unwind" fn(u64, u64, u64) -> u64 = std::mem::transmute(*(f as *const u64).add(2));
        let _f = aff::Own(f);
        return code(f, x, y);
    }
    let y = aff::Own(y);
    let g = rt_apply(f, x);
    rt_apply(g, y.into_raw())
}

pub unsafe fn field(r: u64, label: u64) -> u64 {
    let p = r as *mut u64;
    let pairs = std::slice::from_raw_parts(p.add(1), fields(p));
    pairs.chunks_exact(2).find(|c| c[0] == label).map(|c| c[1]).expect("record field")
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_copy(r: u64) -> u64 {
    let p = r as *mut u64;
    if *(p as *mut u32) == 1 { return r }
    *(p as *mut u32) -= 1;
    let n = fields(p);
    let q = rt_alloc(tag(p), n as u64);
    std::ptr::copy_nonoverlapping(p.add(1), q.add(1), n);
    let mask = raw_mask(q);
    for i in children(q) {
        if skip_child(q, mask, i) { continue }
        inc(*q.add(i));
    }
    q as u64
}

const UNIT: u64 = 1;
const TRUE: u64 = 3;
const FALSE: u64 = 1;

const fn imm(n: i64) -> u64 { ((n << 1) | 1) as u64 }

unsafe fn immortal_cells() -> HashSet<*mut u64> {
    let mut seen: HashSet<*mut u64> = ROOTS.iter().copied().collect();
    let mut stack = ROOTS.clone();
    while let Some(p) = stack.pop() {
        let mask = raw_mask(p);
        for i in children(p) {
            if skip_child(p, mask, i) { continue }
            let f = *p.add(i) as *mut u64;
            if f as u64 & 1 == 0 && !immortal(f) && seen.insert(f) { stack.push(f) }
        }
    }
    seen
}

/// A `--checked` build calls this each time a dying cell becomes a new one in place, for `PURSC_STATS`.
#[no_mangle]
pub unsafe extern "C" fn rt_count_reuse() -> u64 {
    STATS[3] += 1;
    0
}

pub unsafe fn stats_from_here() {
    BASE = (STATS, immortal_cells().len());
}

/// With `PURSC_STATS` set, reports cell allocations/frees and live count at exit (`2` dumps live cells).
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
    let s = [STATS[0] - base[0], STATS[1] - base[1], STATS[2] - base[2], STATS[3] - base[3]];
    let shared = immortal_cells();
    let imm = shared.len() as i64 - imm0 as i64;
    let live = s[1] as i64 - s[2] as i64 - imm;
    let mut out = format!("[pursc] pid={} cells allocated={} freed={} reused={} live at exit={live} (immortal {imm}, system allocations {}, caught throws {})\n", std::process::id(), s[1], s[2], s[3], s[0], effect::CAUGHT);
    if mode == "2" { out += &live_cells(&shared) }
    let _ = std::io::stderr().write_all(out.as_bytes());
}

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

unsafe fn word(v: u64) -> String {
    if v & 1 == 1 { return format!("imm {}", v as i64 >> 1) }
    let p = v as *mut u64;
    if LIVE.as_ref().is_some_and(|live| live.contains(&p)) { summary(p) } else { format!("raw {v:#x}") }
}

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
extern "C" {
    static pursc_inline_alloc: u8;
    static pursc_raw_masks: [u16; 256];
    static pursc_rec_raw_bits: [u64; 64];
    static pursc_frames: usize;
}

#[cfg(test)]
static mut PURSC_RAW_MASKS: [u16; 256] = [0; 256];
#[cfg(test)]
static mut PURSC_REC_RAW_BITS: [u64; 64] = [0; 64];

#[inline(always)]
pub(crate) unsafe fn raw_mask(p: *mut u64) -> u16 {
    let h = *p;
    let t = (h >> 32) & 0xFFFF;
    let n = h >> 48;
    if t < 16 && n < 16 {
        let idx = ((t as usize) << 4) | (n as usize);
        #[cfg(not(test))]
        { *(&raw const pursc_raw_masks).cast::<u16>().add(idx) }
        #[cfg(test)]
        { PURSC_RAW_MASKS[idx] }
    } else {
        0
    }
}

#[inline(always)]
unsafe fn rec_raw_label(lbl: u64) -> bool {
    let id = (lbl >> 1) as usize;
    if id < 4096 {
        #[cfg(not(test))]
        let word = *(&raw const pursc_rec_raw_bits).cast::<u64>().add(id >> 6);
        #[cfg(test)]
        let word = PURSC_REC_RAW_BITS[id >> 6];
        ((word >> (id & 63)) & 1) != 0
    } else {
        false
    }
}

#[inline(always)]
pub(crate) unsafe fn skip_child(p: *mut u64, mask: u16, i: usize) -> bool {
    if mask != 0 {
        i <= 16 && ((mask >> (i - 1)) & 1) != 0
    } else {
        tag(p) == REC && (i & 1) == 0 && rec_raw_label(*p.add(i - 1))
    }
}

#[cfg(not(test))]
const MIN_STACK: usize = 8 << 20;

#[cfg(not(test))]
mod overflow {
    static mut LOW: usize = 0;
    static mut MSG: &[u8] = b"";

    #[cfg(target_os = "macos")]
    unsafe fn stack_low() -> Option<usize> {
        let t = libc::pthread_self();
        Some(libc::pthread_get_stackaddr_np(t) as usize - libc::pthread_get_stacksize_np(t))
    }

    #[cfg(not(target_os = "macos"))]
    unsafe fn stack_low() -> Option<usize> {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) != 0 { return None }
        let (mut addr, mut len) = (std::ptr::null_mut(), 0);
        libc::pthread_attr_getstack(&attr, &mut addr, &mut len);
        libc::pthread_attr_destroy(&mut attr);
        Some(addr as usize)
    }

    pub unsafe fn watch(size: usize) {
        let Some(low) = stack_low() else { return };
        LOW = low;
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

    /// A fault within 1 MiB below the stack (guard pages or stepped frame) is an overflow.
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

#[cfg(not(test))]
fn stack_size(s: &str) -> Option<usize> {
    let s = s.trim().to_ascii_lowercase();
    let (n, shift) = match s.strip_suffix(['k', 'm', 'g']) {
        Some(n) => (n, match s.as_bytes()[s.len() - 1] { b'k' => 10, b'm' => 20, _ => 30 }),
        None => (s.as_str(), 0),
    };
    n.trim().parse::<usize>().ok().and_then(|n| n.checked_shl(shift)).filter(|&n| n >= 64 << 10)
}

/// `process.exitCode`: the status the program exits with when it ends by itself or calls `process.exit()` with no
/// code. Node's default is unset, which exits 0.
static mut EXIT_CODE: Option<i32> = None;

/// When the program started, for `process.uptime()`.
static mut STARTED: Option<std::time::Instant> = None;

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_set_exit_code(code: i64) { EXIT_CODE = Some(code as i32) }

/// The exit code that `process.exitCode` was set to, or -1 when it is unset.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_exit_code() -> i64 { EXIT_CODE.map_or(-1, i64::from) }

/// Seconds since the program started.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uptime() -> f64 { STARTED.map_or(0.0, |t| t.elapsed().as_secs_f64()) }

#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    unsafe { STARTED = Some(std::time::Instant::now()); trace::init(); unwind::register(&raw const pursc_frames) };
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
    unsafe { EXIT_CODE.unwrap_or(0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_heaps_reclaims_empty_bump_chunks() {
        let _g = TEST_LOCK.lock().unwrap();
        unsafe {
            let mut ptrs = Vec::new();
            let mut allocated = 0usize;
            let sizes = [1usize, 2, 4];
            let mut k = 0usize;
            while allocated < 7 * (1 << 20) {
                let n = sizes[k % sizes.len()];
                k += 1;
                let p = rt_alloc(REC, n as u64);
                for i in 1..=n { *p.add(i) = UNIT; }
                ptrs.push(p);
                allocated += 8 * (n + 1);
            }
            let chunks_before = CHUNKS.len();
            assert!(chunks_before >= 6, "expected >= 6 retired chunks, got {chunks_before}");
            for p in ptrs { rt_free_raw(p); }
            let manual = trim_heaps();
            let chunks_after = CHUNKS.len();
            assert!(
                chunks_before - chunks_after >= 2,
                "expected >= 2 reclaimed chunks (before={chunks_before}, after={chunks_after}, manual={manual})"
            );
            assert!(chunks_after <= keep_chunks());
            let q = rt_alloc(REC, 2);
            *q.add(1) = UNIT;
            *q.add(2) = UNIT;
            rt_free(q);
        }
    }

    static mut CALLS: usize = 0;

    unsafe fn throw_after_one() -> u64 {
        CALLS += 1;
        if CALLS >= 2 {
            let msg = string::new_str(&[b"boom"]);
            let err = aff::rt_error(msg);
            dec(msg);
            effect::throw(err);
        }
        string::new_str(&[b"ok"])
    }

    extern "C-unwind" fn cb1(_f: u64, x: u64) -> u64 { unsafe { dec(x); throw_after_one() } }
    extern "C-unwind" fn cb2_b(_f: u64, y: u64) -> u64 { unsafe { dec(y); throw_after_one() } }
    extern "C-unwind" fn cb2_a(_f: u64, x: u64) -> u64 { unsafe { dec(x); effect::effect(cb2_b, &[]) } }
    extern "C-unwind" fn cb_throw_immediate(_f: u64, x: u64) -> u64 {
        unsafe { dec(x); }
        unsafe { CALLS = 2; throw_after_one() }
    }

    unsafe fn assert_no_leak(f: impl FnOnce()) {
        let base = STATS[1] as i64 - STATS[2] as i64;
        CALLS = 0;
        let res = effect::catching(f);
        assert!(res.is_err(), "expected callback to throw");
        dec(effect::take_thrown());
        let after = STATS[1] as i64 - STATS[2] as i64;
        assert_eq!(after - base, 0, "leaked {} cell(s) during unwind", after - base);
    }

    unsafe fn make_str_arr(n: usize) -> u64 {
        let arr = rt_alloc(ARR, 1 + n as u64);
        *arr.add(1) = n as u64;
        for i in 0..n { *arr.add(2 + i) = string::new_str(&[b"item"]); }
        arr as u64
    }

    #[test]
    fn unwind_guards_prevent_leaks_on_callback_throws() {
        let _g = TEST_LOCK.lock().unwrap();
        unsafe {
            let xs = make_str_arr(3);
            let f2 = effect::effect(cb2_a, &[]);
            assert_no_leak(|| { let _ = array::rt_arr_map_with_index(f2, xs); });
            assert_no_leak(|| { let _ = array::rt_arr_foldl(f2, UNIT, xs); });
            dec(f2);
            dec(xs);

            let f1 = effect::effect(cb1, &[]);
            let f1_b = effect::effect(cb1, &[]);
            let fs = rt_alloc(ARR, 3);
            *fs.add(1) = 2;
            *fs.add(2) = f1;
            *fs.add(3) = f1_b;
            let xs2 = make_str_arr(2);
            assert_no_leak(|| { let _ = array::rt_arr_apply(fs as u64, xs2); });
            dec(fs as u64);
            dec(xs2);

            let k1 = string::new_str(&[b"k1"]);
            let k2 = string::new_str(&[b"k2"]);
            let v1 = string::new_str(&[b"v1"]);
            let v2 = string::new_str(&[b"v2"]);
            let pairs = [k1, v1, k2, v2];
            let obj = abi::rt_obj_new(pairs.as_ptr(), 2);
            let fn1 = effect::effect(cb1, &[]);
            let fn2 = effect::effect(cb2_a, &[]);
            assert_no_leak(|| { let _ = object::rt_obj_fmap(obj, fn1); });
            assert_no_leak(|| { let _ = object::rt_obj_map_with_key(obj, fn2); });
            dec(fn1);
            dec(fn2);
            dec(obj);

            let name = string::new_str(&[b"a"]);
            let lbl = imm(10);
            let table = rt_alloc(REC, 2);
            *table.add(1) = name;
            *table.add(2) = lbl;
            let rec = rt_alloc(REC, 4);
            *rec.add(1) = lbl;
            *rec.add(2) = string::new_str(&[b"va"]);
            *rec.add(3) = imm(11);
            *rec.add(4) = string::new_str(&[b"vb"]);
            let fn1 = effect::effect(cb1, &[]);
            assert_no_leak(|| {
                CALLS = 1;
                inc(rec as u64);
                let _ = record::rt_builder_modify(name, fn1, rec as u64, table as u64);
            });
            dec(fn1);
            dec(rec as u64);
            dec(table as u64);

            let fm_f = effect::effect(cb1, &[]);
            let fm_is_just = effect::effect(cb_throw_immediate, &[]);
            let fm_xs = make_str_arr(2);
            assert_no_leak(|| {
                CALLS = 1;
                let _ = array::rt_arr_find_map(UNIT, fm_is_just, fm_f, fm_xs);
            });
            dec(fm_f);
            dec(fm_is_just);
            dec(fm_xs);

            let jstr = string::new_str(&[br#"{"a":[1,true,"x"]}"#]);
            let jfail = effect::effect(cb1, &[]);
            let jsucc = effect::effect(cb_throw_immediate, &[]);
            assert_no_leak(|| {
                let _ = json::rt_json_parse(jfail, jsucc, jstr);
            });
            dec(jfail);
            dec(jsucc);
            dec(jstr);
        }
    }

    /// `cap * 100 + x * 10 + y` for a closure over `cap`: `pair_2` takes both arguments at once, `pair_1` takes
    /// `x` and returns a closure over `cap` and `x` that `pair_y` finishes.
    extern "C-unwind" fn pair_2(f: u64, x: u64, y: u64) -> u64 {
        unsafe { imm((*(f as *const i64).add(3) >> 1) * 100 + (x as i64 >> 1) * 10 + (y as i64 >> 1)) }
    }
    extern "C-unwind" fn pair_1(f: u64, x: u64) -> u64 {
        unsafe {
            let cap = *(f as *const u64).add(if tag(f as *mut u64) == CLO2 { 3 } else { 2 });
            let g = rt_alloc(CLO, 3);
            *g.add(1) = pair_y as *const () as usize as u64;
            *g.add(2) = cap;
            *g.add(3) = x;
            g as u64
        }
    }
    extern "C-unwind" fn pair_y(g: u64, y: u64) -> u64 {
        unsafe {
            let (cap, x) = (*(g as *const i64).add(2) >> 1, *(g as *const i64).add(3) >> 1);
            imm(cap * 100 + x * 10 + (y as i64 >> 1))
        }
    }
    extern "C-unwind" fn throw_2(_f: u64, x: u64, y: u64) -> u64 { unsafe { dec(x); dec(y); throw_after_one() } }

    #[test]
    fn apply2_enters_two_argument_code_and_releases_on_throw() {
        let _g = TEST_LOCK.lock().unwrap();
        unsafe {
            let fast = rt_alloc(CLO2, 3);
            *fast.add(1) = pair_1 as *const () as usize as u64;
            *fast.add(2) = pair_2 as *const () as usize as u64;
            *fast.add(3) = imm(1);
            let slow = rt_alloc(CLO, 2);
            *slow.add(1) = pair_1 as *const () as usize as u64;
            *slow.add(2) = imm(1);
            let allocated = STATS[1];
            inc(fast as u64);
            assert_eq!(rt_apply2(fast as u64, imm(7), imm(2)), imm(172));
            assert_eq!(STATS[1], allocated, "a CLO2 closure takes both arguments without a partial application");
            inc(fast as u64);
            assert_eq!(rt_apply(rt_apply(fast as u64, imm(7)), imm(2)), imm(172));
            inc(slow as u64);
            assert_eq!(rt_apply2(slow as u64, imm(7), imm(2)), imm(172));
            assert_eq!(STATS[1], allocated + 2);
            assert_eq!(*(fast as *mut u32), 1);
            assert_eq!(*(slow as *mut u32), 1);

            // The second argument is released when the first application throws, and both when the code does.
            let thrower = effect::effect(cb1, &[]);
            assert_no_leak(|| { CALLS = 1; inc(thrower); let _ = rt_apply2(thrower, string::new_str(&[b"x"]), string::new_str(&[b"y"])); });
            let fast_thrower = rt_alloc(CLO2, 2);
            *fast_thrower.add(1) = pair_1 as *const () as usize as u64;
            *fast_thrower.add(2) = throw_2 as *const () as usize as u64;
            assert_no_leak(|| { CALLS = 1; inc(fast_thrower as u64); let _ = rt_apply2(fast_thrower as u64, string::new_str(&[b"x"]), string::new_str(&[b"y"])); });
            assert_eq!(*(fast_thrower as *mut u32), 1);
            dec(thrower);
            dec(fast as u64);
            dec(slow as u64);
            dec(fast_thrower as u64);
        }
    }

    #[test]
    fn raw_mask_skips_raw_ctor_fields_on_free_and_copy() {
        let _g = TEST_LOCK.lock().unwrap();
        unsafe {
            let idx = (2usize << 4) | 3usize;
            PURSC_RAW_MASKS[idx] = 0b011;
            let base = STATS[1] as i64 - STATS[2] as i64;
            let s = string::new_str(&[b"hello"]);
            let p = rt_alloc(2, 3);
            *p.add(1) = 0; // even raw Int 0
            *p.add(2) = 0x4000_0000_0000_0000u64; // even raw f64 bits (2.0)
            *p.add(3) = s;
            inc(p as u64);
            let q = rt_copy(p as u64);
            assert_ne!(q, p as u64);
            assert_eq!(*(q as *mut u64).add(1), 0);
            assert_eq!(*(q as *mut u64).add(2), 0x4000_0000_0000_0000u64);
            dec(p as u64);
            dec(q);
            PURSC_RAW_MASKS[idx] = 0;
            let after = STATS[1] as i64 - STATS[2] as i64;
            assert_eq!(after - base, 0, "leaked {} cell(s)", after - base);
        }
    }

    #[test]
    fn rec_raw_bits_skips_raw_record_fields_on_free_and_copy() {
        let _g = TEST_LOCK.lock().unwrap();
        unsafe {
            let l_int = imm(64);
            let l_num = imm(65);
            let l_str = imm(66);
            PURSC_REC_RAW_BITS[64 >> 6] |= 1u64 << (64 & 63);
            PURSC_REC_RAW_BITS[65 >> 6] |= 1u64 << (65 & 63);
            let base = STATS[1] as i64 - STATS[2] as i64;
            let s = string::new_str(&[b"world"]);
            let r = rt_alloc(REC, 6);
            *r.add(1) = l_int;
            *r.add(2) = 0; // even raw Int 0
            *r.add(3) = l_num;
            *r.add(4) = 0x4000_0000_0000_0000u64; // even raw f64 bits (2.0)
            *r.add(5) = l_str;
            *r.add(6) = s;
            inc(r as u64);
            let q = rt_copy(r as u64);
            assert_ne!(q, r as u64);
            assert_eq!(*(q as *mut u64).add(2), 0);
            assert_eq!(*(q as *mut u64).add(4), 0x4000_0000_0000_0000u64);
            dec(r as u64);
            dec(q);
            PURSC_REC_RAW_BITS[64 >> 6] = 0;
            PURSC_REC_RAW_BITS[65 >> 6] = 0;
            let after = STATS[1] as i64 - STATS[2] as i64;
            assert_eq!(after - base, 0, "leaked {} cell(s)", after - base);
        }
    }
}
