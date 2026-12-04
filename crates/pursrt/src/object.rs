//! `Foreign.Object`: string-keyed maps `[header][n_pairs raw][k0, v0, ...]` (`OBJ`) and mutable `STObject`
//! wrappers `[header][obj]` (`STO`).
use super::*;
use crate::effect::cap;
use crate::string::units;

const SENTINEL: u64 = imm(i32::MIN as i64 - 2);

/// Allocates an `OBJ` cell from `[k0, v0, ...]` owned words.
pub(crate) unsafe fn new_obj(pairs: &[u64]) -> u64 {
    let n = pairs.len() / 2;
    let p = rt_alloc(OBJ, 1 + (2 * n) as u64);
    *p.add(1) = n as u64;
    if !pairs.is_empty() {
        std::ptr::copy_nonoverlapping(pairs.as_ptr(), p.add(2), 2 * n);
    }
    p as u64
}

unsafe fn obj_len(obj: u64) -> usize { *(obj as *const u64).add(1) as usize }

pub(crate) unsafe fn obj_pairs<'a>(obj: u64) -> &'a [u64] {
    std::slice::from_raw_parts((obj as *const u64).add(2), 2 * obj_len(obj))
}

unsafe fn same_key(a: u64, b: u64) -> bool {
    if a == b { return true }
    let (ua, ub) = (units(a), units(b));
    ua.len() == ub.len() && ua.iter().eq(ub.iter())
}

unsafe fn find_idx(obj: u64, k: u64) -> Option<usize> {
    obj_pairs(obj).chunks_exact(2).position(|c| same_key(c[0], k))
}

unsafe fn clone_obj(obj: u64) -> u64 {
    let ps = obj_pairs(obj);
    for &w in ps { inc(w); }
    new_obj(ps)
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
pub unsafe extern "C-unwind" fn rt_obj_size(obj: u64) -> u64 { imm(obj_len(obj) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_lookup(no: u64, yes: u64, k: u64, obj: u64) -> u64 {
    match find_idx(obj, k) {
        Some(i) => {
            let v = obj_pairs(obj)[2 * i + 1];
            apply1(yes, v)
        }
        None => { inc(no); no }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_keys(obj: u64) -> u64 {
    let ps = obj_pairs(obj);
    let n = ps.len() / 2;
    let p = rt_alloc(ARR, 1 + n as u64);
    *p.add(1) = n as u64;
    for (i, c) in ps.chunks_exact(2).enumerate() {
        inc(c[0]);
        *p.add(2 + i) = c[0];
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_to_array_with_key(f: u64, obj: u64) -> u64 {
    let ps = obj_pairs(obj);
    let n = ps.len() / 2;
    let p = rt_alloc(ARR, 1 + n as u64);
    *p.add(1) = n as u64;
    for (i, c) in ps.chunks_exact(2).enumerate() {
        *p.add(2 + i) = apply2(f, c[0], c[1]);
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_fmap(obj: u64, f: u64) -> u64 {
    let ps = obj_pairs(obj);
    let mut out = Vec::with_capacity(ps.len());
    for c in ps.chunks_exact(2) {
        inc(c[0]);
        out.push(c[0]);
        out.push(apply1(f, c[1]));
    }
    new_obj(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_map_with_key(obj: u64, f: u64) -> u64 {
    let ps = obj_pairs(obj);
    let mut out = Vec::with_capacity(ps.len());
    for c in ps.chunks_exact(2) {
        inc(c[0]);
        out.push(c[0]);
        out.push(apply2(f, c[0], c[1]));
    }
    new_obj(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_all(f: u64, obj: u64) -> u64 {
    for c in obj_pairs(obj).chunks_exact(2) {
        let r = apply2(f, c[0], c[1]);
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
    let mut acc = mz;
    inc(acc);
    for c in obj_pairs(obj).chunks_exact(2) {
        let step = crate::effect::effect(fold_m_step, &[f, c[0], c[1]]);
        inc(bind_fn);
        let g = rt_apply(bind_fn, acc);
        acc = rt_apply(g, step);
    }
    acc
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_fold_sc(obj: u64, z: u64, f: u64, from_maybe: u64) -> u64 {
    let mut acc = z;
    inc(acc);
    for c in obj_pairs(obj).chunks_exact(2) {
        inc(f);
        inc(acc);
        let g = rt_apply(f, acc);
        inc(c[0]);
        let h = rt_apply(g, c[0]);
        inc(c[1]);
        let mb = rt_apply(h, c[1]);
        inc(from_maybe);
        let fm = rt_apply(from_maybe, SENTINEL);
        let next = rt_apply(fm, mb);
        if next == SENTINEL { break }
        dec(acc);
        acc = next;
    }
    acc
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_unsafe_index(obj: u64, k: u64) -> u64 {
    match find_idx(obj, k) {
        Some(i) => {
            let v = obj_pairs(obj)[2 * i + 1];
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
    let inner = sto_inner(sto);
    let idx = find_idx(inner, k);
    if let (true, Some(i)) = (*(inner as *const u32) == 1, idx) {
        let p = (inner as *mut u64).add(2 + 2 * i + 1);
        inc(v);
        let old = *p;
        *p = v;
        dec(old);
    } else {
        let ps = obj_pairs(inner);
        let mut out = Vec::with_capacity(ps.len() + 2);
        for (i, c) in ps.chunks_exact(2).enumerate() {
            if Some(i) == idx {
                inc(c[0]);
                inc(v);
                out.push(c[0]);
                out.push(v);
            } else {
                inc(c[0]);
                inc(c[1]);
                out.push(c[0]);
                out.push(c[1]);
            }
        }
        if idx.is_none() {
            inc(k);
            inc(v);
            out.push(k);
            out.push(v);
        }
        set_sto_inner(sto, new_obj(&out));
    }
    inc(sto);
    sto
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_obj_st_delete(k: u64, sto: u64, _: u64) -> u64 {
    let inner = sto_inner(sto);
    if let Some(idx) = find_idx(inner, k) {
        let ps = obj_pairs(inner);
        let mut out = Vec::with_capacity(ps.len() - 2);
        for (i, c) in ps.chunks_exact(2).enumerate() {
            if i == idx { continue }
            inc(c[0]);
            inc(c[1]);
            out.push(c[0]);
            out.push(c[1]);
        }
        set_sto_inner(sto, new_obj(&out));
    }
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
