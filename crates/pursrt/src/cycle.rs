//! Generational targeted cycle collector. Reference counting frees every cell but one in a reference cycle, and a
//! cycle needs a store of a pointer into an existing cell. Those stores buffer the cell as a candidate: a recursive box
//! once it is filled, a Lazy once it is forced (when shared), and a Ref once it is written with a tracked pointer.
//!
//! Candidates start in `YOUNG`. Minor collections trace only `YOUNG` using reusable flat tables and promote survivors
//! into `OLD`, so long-lived `Ref`s and their subgraphs are not re-traced on every minor collection. Major collections
//! trace `YOUNG + OLD` when `OLD` grows or accumulates promotions, and at exit under `PURSC_STATS`. Writing an
//! immediate into a buffered `Ref` evicts it immediately.
use super::*;
use std::collections::HashSet as StdSet;
use std::hash::{BuildHasherDefault, Hasher};

/// Cell addresses are 8-aligned and distinct, so one multiply spreads them well enough.
#[derive(Default)]
struct AddrHasher(u64);
impl Hasher for AddrHasher {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, _: &[u8]) { unreachable!() }
    fn write_u64(&mut self, v: u64) { self.0 = (v >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15) }
}
type HashSet<K> = StdSet<K, BuildHasherDefault<AddrHasher>>;

const GRAY: u8 = 0;
const BLACK: u8 = 1;
const WHITE: u8 = 2;
const MIN_ADDED: usize = 1024;
const MIN_MAJOR: usize = 4096;

#[derive(Clone, Copy)]
struct Entry {
    key: u64,
    epoch: u32,
    trial: i64,
    color: u8,
    root: bool,
}

impl Default for Entry {
    fn default() -> Self { Self { key: 0, epoch: 0, trial: 0, color: 0, root: false } }
}

/// Reusable open-addressed table keyed by 8-aligned cell address, cleared in O(1) via epoch increment.
struct FlatTable {
    entries: Vec<Entry>,
    epoch: u32,
    len: usize,
}

impl FlatTable {
    const fn new() -> Self { Self { entries: Vec::new(), epoch: 1, len: 0 } }

    #[inline(always)]
    fn hash(k: u64) -> usize {
        let h = (k >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (h ^ (h >> 32)) as usize
    }

    fn clear(&mut self) {
        if self.epoch == u32::MAX {
            for e in &mut self.entries { e.epoch = 0; }
            self.epoch = 1;
        } else {
            self.epoch += 1;
        }
        self.len = 0;
    }

    fn ensure_cap(&mut self) {
        if self.entries.is_empty() {
            self.entries.resize(256, Entry::default());
            return;
        }
        if (self.len + 1) * 10 >= self.entries.len() * 6 {
            let new_cap = self.entries.len() * 2;
            let mut next = vec![Entry::default(); new_cap];
            let mask = new_cap - 1;
            let ep = self.epoch;
            for e in &self.entries {
                if e.epoch != ep { continue }
                let mut i = Self::hash(e.key) & mask;
                while next[i].epoch == ep { i = (i + 1) & mask; }
                next[i] = *e;
            }
            self.entries = next;
        }
    }

    #[inline(always)]
    fn get(&self, key: u64) -> Option<&Entry> {
        if self.entries.is_empty() { return None }
        let mask = self.entries.len() - 1;
        let ep = self.epoch;
        let mut i = Self::hash(key) & mask;
        loop {
            let e = &self.entries[i];
            if e.epoch != ep { return None }
            if e.key == key { return Some(e) }
            i = (i + 1) & mask;
        }
    }

    #[inline(always)]
    fn get_mut(&mut self, key: u64) -> Option<&mut Entry> {
        if self.entries.is_empty() { return None }
        let mask = self.entries.len() - 1;
        let ep = self.epoch;
        let mut i = Self::hash(key) & mask;
        loop {
            if self.entries[i].epoch != ep { return None }
            if self.entries[i].key == key { return Some(&mut self.entries[i]) }
            i = (i + 1) & mask;
        }
    }

    #[inline(always)]
    fn get_or_insert(&mut self, key: u64, init: impl FnOnce() -> (i64, u8, bool)) -> &mut Entry {
        self.ensure_cap();
        let mask = self.entries.len() - 1;
        let ep = self.epoch;
        let mut i = Self::hash(key) & mask;
        loop {
            if self.entries[i].epoch != ep {
                let (trial, color, root) = init();
                self.entries[i] = Entry { key, epoch: ep, trial, color, root };
                self.len += 1;
                return &mut self.entries[i];
            }
            if self.entries[i].key == key {
                return &mut self.entries[i];
            }
            i = (i + 1) & mask;
        }
    }
}

/// Generational candidate buffers. Each cell holds one counted reference, the buffer's own.
static mut YOUNG: Vec<u64> = Vec::new();
static mut OLD: Vec<u64> = Vec::new();
static mut REFS: Option<HashSet<u64>> = None;

/// Reusable scratch state for trial deletion so collections perform zero heap allocations in steady state.
static mut TABLE: FlatTable = FlatTable::new();
static mut ROOTS: Vec<u64> = Vec::new();
static mut GRAY_Q: Vec<u64> = Vec::new();
static mut SCAN_Q: Vec<u64> = Vec::new();
static mut WHITE_V: Vec<u64> = Vec::new();
static mut BLACK_STACK: Vec<u64> = Vec::new();

static mut SINCE_PURGE: usize = 0;
static mut SINCE_MINOR: usize = 0;
static mut PURGE_AT: usize = MIN_ADDED;
static mut MINOR_AT: usize = MIN_ADDED;
static mut MAJOR_AT: usize = MIN_MAJOR;
static mut PROMOTIONS: usize = 0;

unsafe fn refs() -> &'static mut HashSet<u64> { REFS.get_or_insert_with(HashSet::default) }

unsafe fn rc(p: u64) -> i64 { *(p as *const u32) as i64 }

/// Whether a word is a cell the collector traces: a heap pointer that is not immortal.
unsafe fn tracked(v: u64) -> bool { v & 1 == 0 && v != 0 && !immortal(v as *mut u64) }

unsafe fn is_ref(c: u64) -> bool { tag(c as *mut u64) == REF }

/// Cells written to again and again (a Ref, an ST array or object wrapper, an event emitter) are buffered at most once.
unsafe fn once(c: u64) -> bool { matches!(tag(c as *mut u64), REF | STW | STO | EMIT) }

unsafe fn buffer(cell: u64) -> bool {
    if once(cell) && !refs().insert(cell) { return false }
    inc(cell);
    YOUNG.push(cell);
    true
}

unsafe fn unbuffer(c: u64) {
    if once(c) { refs().remove(&c); }
}

unsafe fn remove_from_buf(buf: &mut Vec<u64>, cell: u64) -> bool {
    if let Some(pos) = buf.iter().position(|&c| c == cell) {
        buf.swap_remove(pos);
        true
    } else {
        false
    }
}

/// `cell` now holds `stored`: a store that may close a cycle. Overwriting a buffered `Ref` with an immediate
/// evicts it immediately so it neither holds an extra reference nor triggers future tracing.
pub(crate) unsafe fn candidate(cell: u64, stored: u64) {
    if !tracked(cell) { return }
    if !tracked(stored) {
        if is_ref(cell) && refs().remove(&cell) {
            let _ = remove_from_buf(&mut YOUNG, cell) || remove_from_buf(&mut OLD, cell);
            dec(cell);
        }
        return;
    }
    if !buffer(cell) { return }
    SINCE_PURGE += 1;
    SINCE_MINOR += 1;
    if SINCE_MINOR >= MINOR_AT {
        minor_collect();
    } else if SINCE_PURGE >= PURGE_AT {
        purge_young();
    }
}

/// Releases candidates in `buf` that only the buffer holds, in buffering order, returning the number kept.
unsafe fn purge_buf(buf: &mut Vec<u64>) -> usize {
    let mut kept = 0;
    for i in 0..buf.len() {
        let c = buf[i];
        if rc(c) == 1 {
            unbuffer(c);
            dec(c);
        } else {
            buf[kept] = c;
            kept += 1;
        }
    }
    buf.truncate(kept);
    kept
}

unsafe fn purge_young() {
    let kept = purge_buf(&mut YOUNG);
    SINCE_PURGE = 0;
    PURGE_AT = MIN_ADDED.max(kept);
}

/// A Lazy `l` after its value `v` is stored in it. A Lazy that only the force's caller holds is in no cycle, so it is
/// not buffered: most forces are of a lazy list's next cell, and a buffered one would stay shared and lose in-place reuse.
pub(crate) unsafe fn forced(l: u64, v: u64) {
    if rc(l) > 1 { candidate(l, v) }
}

/// The box of a recursive value, after its value is stored in it.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cycle_candidate(cell: u64) -> u64 {
    candidate(cell, *(cell as *const u64).add(2));
    UNIT
}

/// Marks the subgraph of `s` black: its children are counted again, since trial deletion took them away.
unsafe fn scan_black(s: u64) {
    TABLE.get_mut(s).unwrap().color = BLACK;
    BLACK_STACK.clear();
    BLACK_STACK.push(s);
    while let Some(p) = BLACK_STACK.pop() {
        let q = p as *mut u64;
        let mask = raw_mask(q);
        for i in children(q) {
            if skip_child(q, mask, i) { continue }
            let c = *q.add(i);
            if !tracked(c) { continue }
            let n = TABLE.get_mut(c).unwrap();
            n.trial += 1;
            if n.color != BLACK {
                n.color = BLACK;
                BLACK_STACK.push(c);
            }
        }
    }
}

/// Runs Bacon–Rajan trial deletion over `ROOTS`, freeing all white cycles and returning `(traced_live)`.
unsafe fn trial_delete(include_old: bool) -> usize {
    TABLE.clear();
    GRAY_Q.clear();
    for &r in &ROOTS {
        TABLE.get_or_insert(r, || {
            GRAY_Q.push(r);
            (rc(r), GRAY, true)
        }).trial -= 1;
    }
    while let Some(p) = GRAY_Q.pop() {
        let q = p as *mut u64;
        let mask = raw_mask(q);
        for i in children(q) {
            if skip_child(q, mask, i) { continue }
            let c = *q.add(i);
            if !tracked(c) { continue }
            TABLE.get_or_insert(c, || {
                GRAY_Q.push(c);
                (rc(c), GRAY, false)
            }).trial -= 1;
        }
    }

    SCAN_Q.clear();
    SCAN_Q.extend_from_slice(&ROOTS);
    while let Some(s) = SCAN_Q.pop() {
        let (trial, color) = {
            let n = TABLE.get(s).unwrap();
            (n.trial, n.color)
        };
        if color != GRAY { continue }
        if trial > 0 {
            scan_black(s);
        } else {
            TABLE.get_mut(s).unwrap().color = WHITE;
            let q = s as *mut u64;
            let mask = raw_mask(q);
            for i in children(q) {
                if skip_child(q, mask, i) { continue }
                let c = *q.add(i);
                if tracked(c) { SCAN_Q.push(c); }
            }
        }
    }

    WHITE_V.clear();
    let ep = TABLE.epoch;
    for e in &TABLE.entries {
        if e.epoch == ep && e.color == WHITE {
            WHITE_V.push(e.key);
        }
    }
    let is_white = |c: u64| tracked(c) && TABLE.get(c).is_some_and(|n| n.color == WHITE);
    for &w in &WHITE_V {
        if !TABLE.get(w).unwrap().root { *(w as *mut u32) += 1 }
    }
    for &w in &WHITE_V {
        let q = w as *mut u64;
        let mask = raw_mask(q);
        for i in children(q) {
            if skip_child(q, mask, i) { continue }
            let c = *q.add(i);
            if is_white(c) {
                *(c as *mut u32) -= 1;
                *q.add(i) = UNIT;
            }
        }
    }
    YOUNG.retain(|&c| !is_white(c));
    if include_old {
        OLD.retain(|&c| !is_white(c));
    }
    for i in 0..WHITE_V.len() {
        unbuffer(WHITE_V[i]);
    }
    for i in 0..WHITE_V.len() {
        let w = WHITE_V[i];
        debug_assert_eq!(rc(w), 1);
        dec(w);
    }
    TABLE.len - WHITE_V.len()
}

/// Collects only `YOUNG`, promoting surviving roots into `OLD`. Triggers a major collection when `OLD` grows.
pub(crate) unsafe fn minor_collect() {
    purge_young();
    SINCE_MINOR = 0;
    if YOUNG.is_empty() {
        MINOR_AT = MIN_ADDED;
        return;
    }
    ROOTS.clear();
    ROOTS.extend_from_slice(&YOUNG);
    let roots_n = ROOTS.len() as u32;
    let t0 = crate::trace::enabled().then(std::time::Instant::now);
    let live = trial_delete(false);
    if let Some(t0) = t0 {
        crate::trace::cycle_collect(false, roots_n, live as u32, t0.elapsed().as_nanos() as u64);
    }
    purge_young();
    let promoted = YOUNG.len();
    OLD.append(&mut YOUNG);
    PURGE_AT = MIN_ADDED;
    MINOR_AT = MIN_ADDED.max(4 * live);
    if promoted > 0 {
        PROMOTIONS += 1;
    }
    if !OLD.is_empty() && (OLD.len() >= MAJOR_AT || PROMOTIONS >= 8) {
        major_collect();
    }
}

/// Collects across both `OLD` and `YOUNG`.
pub(crate) unsafe fn major_collect() {
    purge_buf(&mut OLD);
    purge_young();
    SINCE_MINOR = 0;
    if OLD.is_empty() && YOUNG.is_empty() {
        MINOR_AT = MIN_ADDED;
        MAJOR_AT = MIN_MAJOR;
        PROMOTIONS = 0;
        return;
    }
    ROOTS.clear();
    ROOTS.extend_from_slice(&OLD);
    ROOTS.extend_from_slice(&YOUNG);
    let roots_n = ROOTS.len() as u32;
    let t0 = crate::trace::enabled().then(std::time::Instant::now);
    let live = trial_delete(true);
    if let Some(t0) = t0 {
        crate::trace::cycle_collect(true, roots_n, live as u32, t0.elapsed().as_nanos() as u64);
    }
    OLD.append(&mut YOUNG);
    let old_kept = purge_buf(&mut OLD);
    PURGE_AT = MIN_ADDED;
    MINOR_AT = MIN_ADDED;
    MAJOR_AT = MIN_MAJOR.max(2 * old_kept);
    PROMOTIONS = 0;
}

/// Exit with `PURSC_STATS`: collects, then releases the buffer's references, so that the statistics count what is
/// really live.
pub(crate) unsafe fn finish() {
    major_collect();
    for c in std::mem::take(&mut YOUNG) { dec(c); }
    for c in std::mem::take(&mut OLD) { dec(c); }
    refs().clear();
    TABLE.clear();
    SINCE_PURGE = 0;
    SINCE_MINOR = 0;
    PURGE_AT = MIN_ADDED;
    MINOR_AT = MIN_ADDED;
    MAJOR_AT = MIN_MAJOR;
    PROMOTIONS = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn pair() -> u64 {
        let p = rt_alloc(REC, 2);
        *p.add(1) = UNIT;
        *p.add(2) = UNIT;
        p as u64
    }

    unsafe fn link(from: u64, slot: usize, to: u64) {
        inc(to);
        *(from as *mut u64).add(slot) = to;
    }

    unsafe fn freed_by(f: impl FnOnce()) -> u64 {
        let before = FREED_HERE.with(|c| c.get());
        f();
        FREED_HERE.with(|c| c.get()) - before
    }

    unsafe fn buffered_total() -> usize { YOUNG.len() + OLD.len() }

    #[test]
    fn two_cell_cycle_is_freed() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let a = pair();
            let b = pair();
            link(a, 1, b);
            link(b, 1, a);
            dec(a);
            dec(b);
            buffer(a);
            assert_eq!(freed_by(|| minor_collect()), 2);
            assert_eq!(buffered_total(), 0);
        }
    }

    #[test]
    fn cycle_with_external_reference_survives() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let a = pair();
            let b = pair();
            link(a, 1, b);
            link(b, 1, a);
            dec(b);
            buffer(a);
            assert_eq!(freed_by(|| minor_collect()), 0);
            assert_eq!(rc(a), 3);
            assert_eq!(rc(b), 1);
            assert_eq!(buffered_total(), 1);
            dec(a);
            assert_eq!(freed_by(|| finish()), 2);
            assert_eq!(buffered_total(), 0);
        }
    }

    #[test]
    fn cycle_holding_a_non_cycle_child_frees_the_child() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let a = pair();
            let b = pair();
            let c = pair();
            link(a, 1, b);
            link(b, 1, a);
            link(b, 2, c);
            dec(a);
            dec(b);
            dec(c);
            buffer(a);
            assert_eq!(freed_by(|| minor_collect()), 3);
            assert_eq!(buffered_total(), 0);
        }
    }

    #[test]
    fn young_collection_promotes_live_to_old_and_collects_young_cycle() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let old_r = rt_alloc(REF, 1) as u64;
            let child = pair();
            * (old_r as *mut u64).add(1) = child;
            candidate(old_r, child);
            // Survives minor_collect -> promoted to OLD.
            assert_eq!(freed_by(|| minor_collect()), 0);
            assert_eq!(YOUNG.len(), 0);
            assert_eq!(OLD.len(), 1);

            // Now a garbage cycle in YOUNG is collected without freeing OLD.
            let a = pair();
            let b = pair();
            link(a, 1, b);
            link(b, 1, a);
            dec(a);
            dec(b);
            buffer(a);
            assert_eq!(freed_by(|| minor_collect()), 2);
            assert_eq!(OLD.len(), 1);

            dec(old_r);
            assert_eq!(freed_by(|| finish()), 2);
            assert_eq!(buffered_total(), 0);
        }
    }

    #[test]
    fn old_cycle_is_collected_on_major_and_finish() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let a = pair();
            let b = pair();
            link(a, 1, b);
            link(b, 1, a);
            dec(b);
            buffer(a);
            assert_eq!(freed_by(|| minor_collect()), 0);
            assert_eq!(OLD.len(), 1);
            dec(a);
            // Minor collect no longer touches OLD, major_collect frees it.
            assert_eq!(freed_by(|| minor_collect()), 0);
            assert_eq!(freed_by(|| major_collect()), 2);
            assert_eq!(buffered_total(), 0);
        }
    }

    #[test]
    fn emitter_stored_into_twice_is_buffered_once_and_freed() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let e = rt_alloc(EMIT, 2) as u64;
            *(e as *mut u64).add(1) = UNIT;
            *(e as *mut u64).add(2) = UNIT;
            let a = pair();
            link(e, 1, a);
            link(a, 1, e);
            candidate(e, a);
            candidate(e, a);
            assert_eq!(buffered_total(), 1);
            dec(a);
            dec(e);
            assert_eq!(freed_by(|| finish()), 2);
            assert_eq!(buffered_total(), 0);
        }
    }

    #[test]
    fn ref_overwritten_with_immediate_is_evicted() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            finish();
            let r = rt_alloc(REF, 1) as u64;
            let child = pair();
            *(r as *mut u64).add(1) = child;
            candidate(r, child);
            assert_eq!(buffered_total(), 1);
            assert_eq!(rc(r), 2);
            // Overwrite with UNIT -> evicted immediately.
            *(r as *mut u64).add(1) = UNIT;
            assert_eq!(freed_by(|| dec(child)), 1);
            candidate(r, UNIT);
            assert_eq!(buffered_total(), 0);
            assert_eq!(rc(r), 1);
            assert_eq!(freed_by(|| dec(r)), 1);
        }
    }
}
