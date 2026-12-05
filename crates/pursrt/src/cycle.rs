//! Cycle collector. Reference counting frees every cell but one in a reference cycle, and a cycle needs a store of a
//! pointer into an existing cell. Those stores buffer the cell as a candidate: a recursive box once it is filled, a Lazy
//! once it is forced, a Ref once it is written. `collect` runs trial deletion from the candidates (Bacon and Rajan, 2001)
//! and frees the garbage cycles among them. The ordinary increments and decrements do not change.
use super::*;
use std::collections::{HashMap as StdMap, HashSet as StdSet};
use std::hash::{BuildHasherDefault, Hasher};

/// Cell addresses are 8-aligned and distinct, so one multiply spreads them well enough.
#[derive(Default)]
struct AddrHasher(u64);
impl Hasher for AddrHasher {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, _: &[u8]) { unreachable!() }
    fn write_u64(&mut self, v: u64) { self.0 = (v >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15) }
}
type HashMap<K, V> = StdMap<K, V, BuildHasherDefault<AddrHasher>>;
type HashSet<K> = StdSet<K, BuildHasherDefault<AddrHasher>>;

const GRAY: u8 = 0;
const BLACK: u8 = 1;
const WHITE: u8 = 2;
const MIN_ADDED: usize = 1024;

/// Candidates. Each holds one counted reference, the buffer's own. A box is filled and a Lazy forced only once, so
/// only a Ref can be buffered again while it is buffered; `REFS` keeps it from appearing twice.
static mut CANDIDATES: Vec<u64> = Vec::new();
static mut REFS: Option<HashSet<u64>> = None;
/// Candidates added since the last purge and the last collection, and the counts at which the next ones run. A purge
/// costs the buffer's length, so it waits for as many stores. A collection wastes the live cells it traces, so it waits
/// for four stores per live cell the last one traced; garbage it traced was work it had to do.
static mut SINCE_PURGE: usize = 0;
static mut SINCE_COLLECT: usize = 0;
static mut PURGE_AT: usize = MIN_ADDED;
static mut COLLECT_AT: usize = MIN_ADDED;

struct Node {
    trial: i64,
    color: u8,
    root: bool,
}

unsafe fn refs() -> &'static mut HashSet<u64> { REFS.get_or_insert_with(HashSet::default) }

unsafe fn rc(p: u64) -> i64 { *(p as *const u32) as i64 }

/// Whether a word is a cell the collector traces: a heap pointer that is not immortal.
unsafe fn tracked(v: u64) -> bool { v & 1 == 0 && v != 0 && !immortal(v as *mut u64) }

unsafe fn is_ref(c: u64) -> bool { tag(c as *mut u64) == REF }

unsafe fn buffer(cell: u64) -> bool {
    if is_ref(cell) && !refs().insert(cell) { return false }
    inc(cell);
    CANDIDATES.push(cell);
    true
}

unsafe fn unbuffer(c: u64) {
    if is_ref(c) { refs().remove(&c); }
}

/// `cell` now holds `stored`: a store that may close a cycle.
pub(crate) unsafe fn candidate(cell: u64, stored: u64) {
    if !tracked(stored) || !tracked(cell) || !buffer(cell) { return }
    SINCE_PURGE += 1;
    SINCE_COLLECT += 1;
    if SINCE_COLLECT >= COLLECT_AT {
        collect();
    } else if SINCE_PURGE >= PURGE_AT {
        purge();
    }
}

/// Releases the candidates that only the buffer holds, in buffering order, so that a chain of them, each held by the
/// one buffered before it, goes in one pass.
unsafe fn purge() {
    let mut kept = 0;
    for i in 0..CANDIDATES.len() {
        let c = CANDIDATES[i];
        if rc(c) == 1 {
            unbuffer(c);
            dec(c);
        } else {
            CANDIDATES[kept] = c;
            kept += 1;
        }
    }
    CANDIDATES.truncate(kept);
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
unsafe fn scan_black(s: u64, nodes: &mut HashMap<u64, Node>) {
    nodes.get_mut(&s).unwrap().color = BLACK;
    let mut stack = vec![s];
    while let Some(p) = stack.pop() {
        let q = p as *mut u64;
        for i in children(q) {
            let c = *q.add(i);
            if !tracked(c) { continue }
            let n = nodes.get_mut(&c).unwrap();
            n.trial += 1;
            if n.color != BLACK {
                n.color = BLACK;
                stack.push(c);
            }
        }
    }
}

/// Frees every garbage cycle among the candidates, and the cells only they reach.
pub(crate) unsafe fn collect() {
    purge();
    SINCE_COLLECT = 0;
    if CANDIDATES.is_empty() {
        COLLECT_AT = MIN_ADDED;
        return;
    }
    let roots = CANDIDATES.clone();
    let mut nodes: HashMap<u64, Node> = HashMap::default();
    let mut gray = Vec::new();
    for &r in &roots {
        nodes.entry(r).or_insert_with(|| {
            gray.push(r);
            Node { trial: rc(r), color: GRAY, root: true }
        }).trial -= 1;
    }
    while let Some(p) = gray.pop() {
        let q = p as *mut u64;
        for i in children(q) {
            let c = *q.add(i);
            if !tracked(c) { continue }
            nodes.entry(c).or_insert_with(|| {
                gray.push(c);
                Node { trial: rc(c), color: GRAY, root: false }
            }).trial -= 1;
        }
    }

    let mut scan = roots.clone();
    while let Some(s) = scan.pop() {
        let (trial, color) = {
            let n = &nodes[&s];
            (n.trial, n.color)
        };
        if color != GRAY { continue }
        if trial > 0 {
            scan_black(s, &mut nodes);
        } else {
            nodes.get_mut(&s).unwrap().color = WHITE;
            let q = s as *mut u64;
            for i in children(q) {
                let c = *q.add(i);
                if tracked(c) { scan.push(c) }
            }
        }
    }

    let white: Vec<u64> = nodes.iter().filter(|(_, n)| n.color == WHITE).map(|(p, _)| *p).collect();
    let is_white = |c: u64| tracked(c) && nodes.get(&c).is_some_and(|n| n.color == WHITE);
    for &w in &white {
        if !nodes[&w].root { *(w as *mut u32) += 1 }
    }
    for &w in &white {
        let q = w as *mut u64;
        for i in children(q) {
            let c = *q.add(i);
            if is_white(c) {
                *(c as *mut u32) -= 1;
                *q.add(i) = UNIT;
            }
        }
    }
    CANDIDATES.retain(|&c| !is_white(c));
    for &w in &white { unbuffer(w); }
    for &w in &white {
        debug_assert_eq!(rc(w), 1);
        dec(w);
    }
    let live = nodes.len() - white.len();
    drop(nodes);
    purge();
    COLLECT_AT = MIN_ADDED.max(4 * live);
}

/// Exit with `PURSC_STATS`: collects, then releases the buffer's references, so that the statistics count what is
/// really live.
pub(crate) unsafe fn finish() {
    collect();
    for c in std::mem::take(&mut CANDIDATES) { dec(c) }
    refs().clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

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

    #[test]
    fn two_cell_cycle_is_freed() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            let a = pair();
            let b = pair();
            link(a, 1, b);
            link(b, 1, a);
            dec(a);
            dec(b);
            buffer(a);
            assert_eq!(freed_by(|| collect()), 2);
            assert!(CANDIDATES.is_empty());
        }
    }

    #[test]
    fn cycle_with_external_reference_survives() {
        let _g = LOCK.lock().unwrap();
        unsafe {
            let a = pair();
            let b = pair();
            link(a, 1, b);
            link(b, 1, a);
            dec(b);
            buffer(a);
            assert_eq!(freed_by(|| collect()), 0);
            assert_eq!(rc(a), 3);
            assert_eq!(rc(b), 1);
            assert_eq!(CANDIDATES.len(), 1);
            dec(a);
            assert_eq!(freed_by(|| finish()), 2);
            assert!(CANDIDATES.is_empty());
        }
    }

    #[test]
    fn cycle_holding_a_non_cycle_child_frees_the_child() {
        let _g = LOCK.lock().unwrap();
        unsafe {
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
            assert_eq!(freed_by(|| collect()), 3);
            assert!(CANDIDATES.is_empty());
        }
    }
}
