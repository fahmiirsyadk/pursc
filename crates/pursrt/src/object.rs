//! `Foreign.Object`: string-keyed maps as `OBJ` cells, and mutable `STObject` wrappers `[header][obj]` (`STO`).
//!
//! An `OBJ` cell is `[header][used, raw][live, raw][capacity, raw][k0, v0, ...][table, raw]`. Pairs sit in insertion
//! order; a deleted pair leaves a vacant slot until the cell is rebuilt. The table is open addressing over slot
//! numbers (`slot + 1`, `0` for empty, `DELETED` for removed) with twice as many entries as slots, so it is never
//! more than half full. Capacity is a power of two. Enumeration follows JavaScript's key order (see `entries`).
use super::*;
use crate::aff::Own;
use crate::effect::cap;
use crate::string::units;

const SENTINEL: u64 = imm(i32::MIN as i64 - 2);
/// Words before the pairs: `used`, `live` and `capacity`, all raw.
const HEAD: usize = 4;
/// Key of an unused or deleted pair slot: an immediate that no key is.
const VACANT: u64 = imm(-1);
/// Table entry of a deleted pair.
const DELETED: u32 = u32::MAX;

unsafe fn used(p: *mut u64) -> usize { *p.add(1) as usize }
unsafe fn live(p: *mut u64) -> usize { *p.add(2) as usize }
unsafe fn capacity(p: *mut u64) -> usize { *p.add(3) as usize }
unsafe fn key(p: *mut u64, s: usize) -> u64 { *p.add(HEAD + 2 * s) }
unsafe fn val(p: *mut u64, s: usize) -> u64 { *p.add(HEAD + 2 * s + 1) }
unsafe fn table(p: *mut u64) -> *mut u32 { p.add(HEAD + 2 * capacity(p)) as *mut u32 }

/// The counted fields of an `OBJ` cell: its pair slots. The counters and the table are raw.
pub(crate) unsafe fn pair_children(p: *mut u64) -> std::ops::RangeInclusive<usize> { HEAD..=HEAD - 1 + 2 * capacity(p) }

/// Words after the header of an `OBJ` cell.
pub(crate) unsafe fn cell_words(p: *mut u64) -> usize { HEAD + 3 * capacity(p) }

/// Slots for `n` pairs: a power of two, so the table can be masked.
fn capacity_for(n: usize) -> usize { if n == 0 { 0 } else { n.next_power_of_two().max(4) } }

unsafe fn alloc(cap: usize) -> *mut u64 {
    let p = rt_alloc(OBJ, (HEAD + 3 * cap) as u64);
    *p.add(1) = 0;
    *p.add(2) = 0;
    *p.add(3) = cap as u64;
    for s in 0..cap {
        *p.add(HEAD + 2 * s) = VACANT;
        *p.add(HEAD + 2 * s + 1) = UNIT;
    }
    std::ptr::write_bytes(table(p), 0, 2 * cap);
    p
}

unsafe fn hash(k: u64) -> u64 {
    let mut h = units(k).iter().fold(0xcbf2_9ce4_8422_2325u64, |h, u| (h ^ u as u64).wrapping_mul(0x0100_0000_01b3));
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

unsafe fn same_key(a: u64, b: u64) -> bool {
    if a == b { return true }
    let (ua, ub) = (units(a), units(b));
    ua.len() == ub.len() && ua.iter().eq(ub.iter())
}

/// The slot of key `k` in the object, if present.
unsafe fn find_idx(obj: u64, k: u64) -> Option<usize> {
    let p = obj as *mut u64;
    let cap = capacity(p);
    if cap == 0 { return None }
    let (t, mask) = (table(p), 2 * cap - 1);
    let mut i = hash(k) as usize & mask;
    loop {
        match *t.add(i) {
            0 => return None,
            DELETED => {}
            e => if same_key(key(p, e as usize - 1), k) { return Some(e as usize - 1) },
        }
        i = (i + 1) & mask;
    }
}

/// Adds a pair at the end, for a key that is not present in a cell with room. The cell owns both words.
unsafe fn append(p: *mut u64, k: u64, v: u64) {
    let s = used(p);
    *p.add(HEAD + 2 * s) = k;
    *p.add(HEAD + 2 * s + 1) = v;
    *p.add(1) = (s + 1) as u64;
    *p.add(2) += 1;
    let (t, mask) = (table(p), 2 * capacity(p) - 1);
    let mut i = hash(k) as usize & mask;
    while *t.add(i) != 0 { i = (i + 1) & mask }
    *t.add(i) = s as u32 + 1;
}

/// Stores `v` under `k` in a cell with room, both borrowed: a present key keeps its position.
unsafe fn upsert(p: *mut u64, k: u64, v: u64) {
    match find_idx(p as u64, k) {
        Some(s) => {
            inc(v);
            let old = val(p, s);
            *p.add(HEAD + 2 * s + 1) = v;
            dec(old);
        }
        None => {
            inc(k);
            inc(v);
            append(p, k, v);
        }
    }
}

/// Removes the pair in slot `s` and releases its words; the slot stays vacant until the cell is rebuilt.
unsafe fn remove(p: *mut u64, s: usize) {
    let (k, v) = (key(p, s), val(p, s));
    let (t, mask) = (table(p), 2 * capacity(p) - 1);
    let mut i = hash(k) as usize & mask;
    while *t.add(i) != s as u32 + 1 { i = (i + 1) & mask }
    *t.add(i) = DELETED;
    *p.add(HEAD + 2 * s) = VACANT;
    *p.add(HEAD + 2 * s + 1) = UNIT;
    *p.add(2) -= 1;
    dec(k);
    dec(v);
}

/// A new cell of `cap` slots holding the live pairs of `src` in their order. It takes its own references.
unsafe fn rebuild(src: *mut u64, cap: usize) -> *mut u64 {
    let p = alloc(cap);
    for s in 0..used(src) {
        let k = key(src, s);
        if k == VACANT { continue }
        let v = val(src, s);
        inc(k);
        inc(v);
        append(p, k, v);
    }
    p
}

unsafe fn grown_capacity(p: *mut u64) -> usize { capacity_for(2 * (live(p) + 1)) }

/// The STO's object, uniquely owned by the STO so it can be mutated in place. A shared object is copied, and a full
/// one is copied into a larger cell when `grow` is set.
unsafe fn writable(sto: u64, grow: bool) -> *mut u64 {
    let inner = sto_inner(sto) as *mut u64;
    let full = used(inner) == capacity(inner);
    if *(inner as *const u32) == 1 && !(grow && full) { return inner }
    let cap = if grow && full { grown_capacity(inner) } else { capacity(inner) };
    let copy = rebuild(inner, cap);
    set_sto_inner(sto, copy as u64);
    copy
}

/// The array indices a key names: canonical decimal integers up to 2^32 - 2.
unsafe fn array_index(k: u64) -> Option<u32> {
    let u = units(k);
    let len = u.len();
    if len == 0 || len > 10 || (len > 1 && u.at(0) == b'0' as u16) { return None }
    let mut n: u64 = 0;
    for i in 0..len {
        let c = u.at(i);
        if !(b'0' as u16..=b'9' as u16).contains(&c) { return None }
        n = n * 10 + (c - b'0' as u16) as u64;
    }
    (n <= 4_294_967_294).then_some(n as u32)
}

/// Allocates an `OBJ` cell from `[k0, v0, ...]` owned words. A repeated key keeps its first position and takes the
/// last value, as an object literal does.
pub(crate) unsafe fn new_obj(pairs: &[u64]) -> u64 {
    let p = alloc(capacity_for(pairs.len() / 2));
    for c in pairs.chunks_exact(2) {
        upsert(p, c[0], c[1]);
        dec(c[0]);
        dec(c[1]);
    }
    p as u64
}

/// The live pairs in JavaScript's key order: array indices ascending, then the other keys in insertion order.
/// Borrowed.
pub(crate) unsafe fn entries(obj: u64) -> Vec<(u64, u64)> {
    let p = obj as *mut u64;
    let mut indexed = Vec::new();
    let mut named = Vec::new();
    for s in 0..used(p) {
        let k = key(p, s);
        if k == VACANT { continue }
        let v = val(p, s);
        match array_index(k) {
            Some(i) => indexed.push((i, k, v)),
            None => named.push((k, v)),
        }
    }
    indexed.sort_unstable_by_key(|e| e.0);
    indexed.into_iter().map(|(_, k, v)| (k, v)).chain(named).collect()
}

unsafe fn clone_obj(obj: u64) -> u64 {
    let p = obj as *mut u64;
    rebuild(p, capacity(p)) as u64
}

unsafe fn wrap_sto(obj: u64) -> u64 {
    let p = rt_alloc(STO, 1);
    *p.add(1) = obj;
    p as u64
}

unsafe fn sto_inner(sto: u64) -> u64 { *(sto as *const u64).add(1) }

unsafe fn set_sto_inner(sto: u64, obj: u64) {
    let p = (sto as *mut u64).add(1);
    let old = *p;
    *p = obj;
    dec(old);
}

unsafe fn apply1(f: u64, x: u64) -> u64 { inc(f); inc(x); rt_apply(f, x) }

unsafe fn apply2(f: u64, x: u64, y: u64) -> u64 {
    let g = apply1(f, x);
    inc(y);
    rt_apply(g, y)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_empty() -> u64 { new_obj(&[]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_from_record(r: u64, table: u64) -> u64 {
    let mut out = Vec::new();
    for c in crate::record::pairs(r as *mut u64).chunks_exact(2) {
        inc(c[1]);
        out.extend([crate::record::label_name(c[0], table), c[1]]);
    }
    new_obj(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_size(obj: u64) -> u64 { imm(live(obj as *mut u64) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_lookup(no: u64, yes: u64, k: u64, obj: u64) -> u64 {
    match find_idx(obj, k) {
        Some(s) => {
            let v = val(obj as *mut u64, s);
            apply1(yes, v)
        }
        None => { inc(no); no }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_keys(obj: u64) -> u64 {
    let es = entries(obj);
    let p = rt_alloc(ARR, 1 + es.len() as u64);
    *p.add(1) = es.len() as u64;
    for (i, (k, _)) in es.into_iter().enumerate() {
        inc(k);
        *p.add(2 + i) = k;
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_to_array_with_key(f: u64, obj: u64) -> u64 {
    let es = entries(obj);
    let p = rt_alloc(ARR, 1 + es.len() as u64);
    *p.add(1) = es.len() as u64;
    for (i, (k, v)) in es.into_iter().enumerate() {
        *p.add(2 + i) = apply2(f, k, v);
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_fmap(obj: u64, f: u64) -> u64 {
    let es = entries(obj);
    let out = alloc(capacity_for(es.len()));
    for (k, v) in es {
        inc(k);
        let nv = apply1(f, v);
        append(out, k, nv);
    }
    out as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_map_with_key(obj: u64, f: u64) -> u64 {
    let es = entries(obj);
    let out = alloc(capacity_for(es.len()));
    for (k, v) in es {
        inc(k);
        let nv = apply2(f, k, v);
        append(out, k, nv);
    }
    out as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_all(f: u64, obj: u64) -> u64 {
    for (k, v) in entries(obj) {
        let r = apply2(f, k, v);
        let ok = r == TRUE;
        dec(r);
        if !ok { return FALSE }
    }
    TRUE
}

extern "C-unwind" fn fold_m_step(c: u64, z: u64) -> u64 {
    unsafe {
        let (f, k, v) = (cap(c, 0), cap(c, 1), cap(c, 2));
        inc(f);
        let g = rt_apply(f, z);
        inc(k);
        let h = rt_apply(g, k);
        inc(v);
        rt_apply(h, v)
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_fold_m(bind_fn: u64, f: u64, mz: u64, obj: u64) -> u64 {
    let mut acc = Own::share(mz);
    for (k, v) in entries(obj) {
        let step = Own(crate::effect::effect(fold_m_step, &[f, k, v]));
        inc(bind_fn);
        let g = rt_apply(bind_fn, acc.into_raw());
        acc = Own(rt_apply(g, step.into_raw()));
    }
    acc.into_raw()
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_fold_sc(obj: u64, z: u64, f: u64, from_maybe: u64) -> u64 {
    let mut acc = Own::share(z);
    for (k, v) in entries(obj) {
        inc(f);
        inc(acc.raw());
        let g = rt_apply(f, acc.raw());
        inc(k);
        let h = rt_apply(g, k);
        inc(v);
        let mb = rt_apply(h, v);
        inc(from_maybe);
        let fm = rt_apply(from_maybe, SENTINEL);
        let next = rt_apply(fm, mb);
        if next == SENTINEL { break }
        acc = Own(next);
    }
    acc.into_raw()
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_unsafe_index(obj: u64, k: u64) -> u64 {
    match find_idx(obj, k) {
        Some(s) => {
            let v = val(obj as *mut u64, s);
            inc(v);
            v
        }
        None => crate::string::throw("Foreign.Object.Unsafe.unsafeIndex: missing key"),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_copy_st(x: u64, _: u64) -> u64 {
    if tag(x as *mut u64) == STO {
        clone_obj(sto_inner(x))
    } else {
        wrap_sto(clone_obj(x))
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_run_st(st: u64) -> u64 {
    inc(st);
    let sto = rt_apply(st, UNIT);
    let obj = sto_inner(sto);
    inc(obj);
    dec(sto);
    obj
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_lookup_st(no: u64, yes: u64, k: u64, sto: u64, _: u64) -> u64 {
    rt_obj_lookup(no, yes, k, sto_inner(sto))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_st_new(_: u64) -> u64 { wrap_sto(new_obj(&[])) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_st_peek(just: u64, nothing: u64, k: u64, sto: u64, _: u64) -> u64 {
    rt_obj_lookup(nothing, just, k, sto_inner(sto))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_st_poke(k: u64, v: u64, sto: u64, _: u64) -> u64 {
    upsert(writable(sto, true), k, v);
    crate::cycle::candidate(sto, v);
    inc(sto);
    sto
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_st_delete(k: u64, sto: u64, _: u64) -> u64 {
    let p = writable(sto, false);
    if let Some(s) = find_idx(p as u64, k) { remove(p, s) }
    inc(sto);
    sto
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_st_unsafe_freeze(sto: u64, _: u64) -> u64 {
    let obj = sto_inner(sto);
    inc(obj);
    obj
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::string::new_str;

    #[test]
    fn st_object_lifecycle_and_counts() {
        let _g = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let sto = rt_obj_st_new(UNIT);
            let k1 = new_str(&[b"alpha"]);
            let k2 = new_str(&[b"beta"]);
            let v1 = new_str(&[b"one"]);
            let v2 = new_str(&[b"two"]);
            let r1 = rt_obj_st_poke(k1, v1, sto, UNIT);
            dec(r1);
            let r2 = rt_obj_st_poke(k2, v2, sto, UNIT);
            dec(r2);
            let obj = rt_obj_st_unsafe_freeze(sto, UNIT);
            assert_eq!(rt_obj_size(obj), imm(2));
            assert!(find_idx(obj, k1).is_some());
            assert!(find_idx(obj, k2).is_some());
            let r3 = rt_obj_st_delete(k1, sto, UNIT);
            dec(r3);
            let obj2 = rt_obj_st_unsafe_freeze(sto, UNIT);
            assert_eq!(rt_obj_size(obj2), imm(1));
            assert!(find_idx(obj2, k1).is_none());
            assert_eq!(rt_obj_size(obj), imm(2));
            dec(obj);
            dec(obj2);
            dec(sto);
            dec(k1);
            dec(k2);
            dec(v1);
            dec(v2);
        }
    }
}
