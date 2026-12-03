//! Arrays: `[header][length][elements...]` cells, mapped, bound, concatenated, compared and shown.
use super::*;
use crate::string::{from_units, units};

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
    let mut out = vec![b'[' as u16];
    for (i, &x) in elems(xs).iter().enumerate() {
        if i > 0 { out.push(b',' as u16) }
        let s = apply1(f, x);
        out.extend(units(s).iter());
        dec(s);
    }
    out.push(b']' as u16);
    from_units(&out)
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
