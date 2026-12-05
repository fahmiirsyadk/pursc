//! Arrays: `[header][length, raw][elements...]` cells for pure arrays, mapped, bound, concatenated, compared and
//! shown, and the foreigns of Data.Array, Data.Array.ST and the array instances of the Prelude's packages. A
//! mutable array is a wrapper cell (`STW`) around a buffer with spare room (`STA`), so that growing it keeps the
//! identity that the program holds. Callbacks take their function borrowed.
use super::*;
use crate::aff::Own;
use crate::effect::{cap, effect};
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

/// An array of `n` units, so that releasing it before its elements are set is safe.
unsafe fn new_arr_units(n: usize) -> *mut u64 {
    let p = new_arr(n);
    for i in 0..n { *p.add(2 + i) = UNIT }
    p
}

/// Owned results of a callback loop that have not been stored yet: released if a later callback throws.
pub(crate) struct Parts(pub(crate) Vec<u64>);

impl Drop for Parts {
    fn drop(&mut self) { for &q in &self.0 { unsafe { dec(q) } } }
}

/// `f x`, with `f` and `x` borrowed; the result is owned.
unsafe fn apply1(f: u64, x: u64) -> u64 { inc(f); inc(x); rt_apply(f, x) }

/// `f x y`, with `f`, `x` and `y` borrowed; the result is owned.
unsafe fn apply2(f: u64, x: u64, y: u64) -> u64 { let g = apply1(f, x); inc(y); rt_apply(g, y) }

/// A borrowed word as an owned one.
unsafe fn borrowed(x: u64) -> u64 { inc(x); x }

/// The array of borrowed elements `xs`, which gain a reference each.
unsafe fn share(xs: &[u64]) -> u64 {
    let p = new_arr(xs.len());
    for (i, &x) in xs.iter().enumerate() { inc(x); *p.add(2 + i) = x }
    p as u64
}

/// The array of owned elements `xs`, which it takes over.
unsafe fn own(xs: &[u64]) -> u64 {
    let p = new_arr(xs.len());
    std::ptr::copy_nonoverlapping(xs.as_ptr(), p.add(2), xs.len());
    p as u64
}

/// `nothing`, borrowed, as the owned result.
unsafe fn none(nothing: u64) -> u64 { inc(nothing); nothing }

/// `just x` for an owned `x`.
unsafe fn some(just: u64, x: u64) -> u64 { let r = apply1(just, x); dec(x); r }

/// Whether `p x` is true; the result is not kept.
unsafe fn truthy(p: u64, x: u64) -> bool { let r = apply1(p, x); let t = r == TRUE; dec(r); t }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_map(f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let out = Own(new_arr_units(es.len()) as u64);
    for (i, &x) in es.iter().enumerate() { *(out.raw() as *mut u64).add(2 + i) = apply1(f, x) }
    out.into_raw()
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_bind(xs: u64, f: u64) -> u64 {
    let mut parts = Parts(vec![]);
    for &x in elems(xs) { parts.0.push(apply1(f, x)) }
    let p = new_arr(parts.0.iter().map(|&q| elems(q).len()).sum());
    let mut k = 0;
    for q in std::mem::take(&mut parts.0) {
        for &y in elems(q) { inc(y); *p.add(2 + k) = y; k += 1 }
        dec(q);
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_concat(a: u64, b: u64) -> u64 {
    let (xs, ys) = (elems(a), elems(b));
    share(&[xs, ys].concat())
}

/// Joins the shown elements as `[a,b,c]`, as Prelude's `showArrayImpl` does.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_show_arr(f: u64, xs: u64) -> u64 {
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
pub unsafe extern "C-unwind" fn rt_arr_eq(f: u64, a: u64, b: u64) -> u64 {
    let (xs, ys) = (elems(a), elems(b));
    if xs.len() == ys.len() && xs.iter().zip(ys).all(|(&x, &y)| apply2(f, x, y) == TRUE) { TRUE } else { FALSE }
}

/// Int in the Prelude's delta convention (`compare 0 delta`): the first nonzero element delta decides,
/// then the longer array is smaller.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_ord(f: u64, a: u64, b: u64) -> u64 {
    let (xs, ys) = (elems(a), elems(b));
    for (&x, &y) in xs.iter().zip(ys) {
        let r = apply2(f, x, y);
        if r != imm(0) { return r }
    }
    imm(-(xs.len().cmp(&ys.len()) as i64))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_range(a: u64, b: u64) -> u64 {
    let (s, e) = (a as i64 >> 1, b as i64 >> 1);
    let step = if s > e { -1 } else { 1 };
    let n = ((e - s) * step + 1) as usize;
    let p = new_arr(n);
    for k in 0..n { *p.add(2 + k) = imm(s + step * k as i64) }
    p as u64
}

/// The prelude test's `makeArray`: `[0, 1, .., n - 1]`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_test_make_array(n: u64) -> u64 {
    let n = (n as i64 >> 1).max(0) as usize;
    let p = new_arr(n);
    for k in 0..n { *p.add(2 + k) = imm(k as i64) }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_replicate(n: u64, x: u64) -> u64 {
    let k = (n as i64 >> 1).max(0) as usize;
    let p = new_arr(k);
    for i in 0..k { inc(x); *p.add(2 + i) = x }
    p as u64
}

/// A list cell `[head, tail]` that `fromFoldableImpl`'s `foldr` builds with `curryCons`.
extern "C-unwind" fn cons_tail(f: u64, t: u64) -> u64 {
    unsafe {
        let h = borrowed(cap(f, 0));
        let p = rt_alloc(LIST, 2);
        *p.add(1) = h;
        *p.add(2) = t;
        p as u64
    }
}

extern "C-unwind" fn cons_head(_: u64, h: u64) -> u64 {
    unsafe {
        let c = effect(cons_tail, &[h]);
        dec(h);
        c
    }
}

extern "C-unwind" fn list_to_array(_: u64, list: u64) -> u64 {
    unsafe {
        let mut out = vec![];
        let mut p = list;
        while p & 1 == 0 {
            let cell = p as *mut u64;
            out.push(borrowed(*cell.add(1)));
            p = *cell.add(2);
        }
        dec(list);
        own(&out)
    }
}

extern "C-unwind" fn final_cell(_: u64, h: u64) -> u64 {
    unsafe {
        let p = rt_alloc(LIST, 2);
        *p.add(1) = h;
        *p.add(2) = UNIT;
        p as u64
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_from_foldable(foldr: u64, xs: u64) -> u64 {
    let c = Own(effect(cons_head, &[]));
    let g = Own(apply1(foldr, c.raw()));
    drop(c);
    let h = Own(apply1(g.raw(), UNIT));
    drop(g);
    let list = apply1(h.raw(), xs);
    drop(h);
    list_to_array(0, list)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_uncons(empty: u64, next: u64, xs: u64) -> u64 {
    match elems(xs).split_first() {
        None => apply1(empty, UNIT),
        Some((&x, rest)) => {
            let t = Own(share(rest));
            apply2(next, x, t.raw())
        }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_index(just: u64, nothing: u64, xs: u64, i: u64) -> u64 {
    match usize::try_from(i as i64 >> 1).ok().and_then(|k| elems(xs).get(k)) {
        Some(&x) => apply1(just, x),
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_find_map(nothing: u64, is_just: u64, f: u64, xs: u64) -> u64 {
    for &x in elems(xs) {
        let r = apply1(f, x);
        if truthy(is_just, r) { return r }
        dec(r);
    }
    none(nothing)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_find_index(just: u64, nothing: u64, f: u64, xs: u64) -> u64 {
    match elems(xs).iter().position(|&x| truthy(f, x)) {
        Some(i) => apply1(just, imm(i as i64)),
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_find_last_index(just: u64, nothing: u64, f: u64, xs: u64) -> u64 {
    match elems(xs).iter().rposition(|&x| truthy(f, x)) {
        Some(i) => apply1(just, imm(i as i64)),
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_insert_at(just: u64, nothing: u64, i: u64, a: u64, l: u64) -> u64 {
    let es = elems(l);
    match usize::try_from(i as i64 >> 1).ok().filter(|&k| k <= es.len()) {
        Some(k) => { let r = share(&[&es[..k], std::slice::from_ref(&a), &es[k..]].concat()); some(just, r) }
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_delete_at(just: u64, nothing: u64, i: u64, l: u64) -> u64 {
    let es = elems(l);
    match usize::try_from(i as i64 >> 1).ok().filter(|&k| k < es.len()) {
        Some(k) => { let r = share(&[&es[..k], &es[k + 1..]].concat()); some(just, r) }
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_update_at(just: u64, nothing: u64, i: u64, a: u64, l: u64) -> u64 {
    let es = elems(l);
    match usize::try_from(i as i64 >> 1).ok().filter(|&k| k < es.len()) {
        Some(k) => { let r = share(&[&es[..k], std::slice::from_ref(&a), &es[k + 1..]].concat()); some(just, r) }
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_reverse(l: u64) -> u64 {
    let v: Vec<u64> = elems(l).iter().rev().copied().collect();
    share(&v)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_concat_all(xss: u64) -> u64 {
    let v: Vec<u64> = elems(xss).iter().flat_map(|&xs| elems(xs).iter().copied()).collect();
    share(&v)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_filter(f: u64, xs: u64) -> u64 {
    let kept: Vec<u64> = elems(xs).iter().copied().filter(|&x| truthy(f, x)).collect();
    share(&kept)
}

/// The record `{ yes, no }`, with the labels the runtime is given (see `label::YES` and `label::NO`).
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_partition(f: u64, xs: u64) -> u64 {
    let (mut yes, mut no) = (vec![], vec![]);
    for &x in elems(xs) { if truthy(f, x) { yes.push(x) } else { no.push(x) } }
    let p = rt_alloc(REC, 4);
    *p.add(1) = label::YES;
    *p.add(2) = share(&yes);
    *p.add(3) = label::NO;
    *p.add(4) = share(&no);
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_scanl(f: u64, b: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let out = Own(new_arr_units(es.len()) as u64);
    let mut acc = Own(borrowed(b));
    for (i, &x) in es.iter().enumerate() {
        let next = apply2(f, acc.raw(), x);
        *(out.raw() as *mut u64).add(2 + i) = borrowed(next);
        acc = Own(next);
    }
    out.into_raw()
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_scanr(f: u64, b: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let out = Own(new_arr_units(es.len()) as u64);
    let mut acc = Own(borrowed(b));
    for (i, &x) in es.iter().enumerate().rev() {
        let next = apply2(f, x, acc.raw());
        *(out.raw() as *mut u64).add(2 + i) = borrowed(next);
        acc = Own(next);
    }
    out.into_raw()
}

/// The ordering `fromOrdering (compare x y)`, as an Int.
unsafe fn order(cmp: u64, fo: u64, x: u64, y: u64) -> i64 {
    let r = Own(apply2(cmp, x, y));
    apply1(fo, r.raw()) as i64 >> 1
}

/// Stable merge sort of the elements of `xs1` (with `xs2` as scratch), as Data.Array's JS sorts: each
/// call merges the sorted halves of `xs2` into `xs1`.
unsafe fn merge_from_to(cmp: u64, fo: u64, xs1: *mut u64, xs2: *mut u64, from: usize, to: usize) {
    let mid = from + ((to - from) >> 1);
    if mid - from > 1 { merge_from_to(cmp, fo, xs2, xs1, from, mid) }
    if to - mid > 1 { merge_from_to(cmp, fo, xs2, xs1, mid, to) }
    let (mut i, mut j, mut k) = (from, mid, from);
    while i < mid && j < to {
        let (x, y) = (*xs2.add(i), *xs2.add(j));
        if order(cmp, fo, x, y) > 0 { *xs1.add(k) = y; j += 1 } else { *xs1.add(k) = x; i += 1 }
        k += 1;
    }
    while i < mid { *xs1.add(k) = *xs2.add(i); i += 1; k += 1 }
    while j < to { *xs1.add(k) = *xs2.add(j); j += 1; k += 1 }
}

/// Sorts the words in `v` (which it permutes, so their references are not counted again).
unsafe fn sort_words(cmp: u64, fo: u64, v: &mut [u64]) {
    if v.len() < 2 { return }
    let mut scratch = v.to_vec();
    merge_from_to(cmp, fo, v.as_mut_ptr(), scratch.as_mut_ptr(), 0, v.len());
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_sort_by(cmp: u64, fo: u64, xs: u64) -> u64 {
    let mut v = elems(xs).to_vec();
    sort_words(cmp, fo, &mut v);
    share(&v)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_slice(s: u64, e: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let n = es.len() as i64;
    let norm = |v: i64| -> usize { (if v < 0 { (n + v).max(0) } else { v.min(n) }) as usize };
    let (a, b) = (norm(s as i64 >> 1), norm(e as i64 >> 1));
    share(&es[a..b.max(a)])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_zip_with(f: u64, xs: u64, ys: u64) -> u64 {
    let (xs, ys) = (elems(xs), elems(ys));
    let n = xs.len().min(ys.len());
    let out = Own(new_arr_units(n) as u64);
    for i in 0..n { *(out.raw() as *mut u64).add(2 + i) = apply2(f, xs[i], ys[i]) }
    out.into_raw()
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_any(p: u64, xs: u64) -> u64 {
    if elems(xs).iter().any(|&x| truthy(p, x)) { TRUE } else { FALSE }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_all(p: u64, xs: u64) -> u64 {
    if elems(xs).iter().all(|&x| truthy(p, x)) { TRUE } else { FALSE }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_unsafe_index(xs: u64, i: u64) -> u64 { borrowed(elems(xs)[(i as i64 >> 1) as usize]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_foldr(f: u64, init: u64, xs: u64) -> u64 {
    let mut acc = borrowed(init);
    for &x in elems(xs).iter().rev() {
        let next = apply2(f, x, acc);
        dec(acc);
        acc = next;
    }
    acc
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_foldl(f: u64, init: u64, xs: u64) -> u64 {
    let mut acc = borrowed(init);
    for &x in elems(xs) {
        let next = apply2(f, acc, x);
        dec(acc);
        acc = next;
    }
    acc
}

extern "C-unwind" fn arr1(_: u64, a: u64) -> u64 { unsafe { own(&[a]) } }

extern "C-unwind" fn arr2(_: u64, a: u64) -> u64 {
    unsafe {
        let c = effect(arr2_end, &[a]);
        dec(a);
        c
    }
}

extern "C-unwind" fn arr2_end(f: u64, b: u64) -> u64 { unsafe { own(&[borrowed(cap(f, 0)), b]) } }

extern "C-unwind" fn arr3(_: u64, a: u64) -> u64 {
    unsafe {
        let c = effect(arr3_mid, &[a]);
        dec(a);
        c
    }
}

extern "C-unwind" fn arr3_mid(f: u64, b: u64) -> u64 {
    unsafe {
        let c = effect(arr3_end, &[cap(f, 0), b]);
        dec(b);
        c
    }
}

extern "C-unwind" fn arr3_end(f: u64, c: u64) -> u64 { unsafe { own(&[borrowed(cap(f, 0)), borrowed(cap(f, 1)), c]) } }

extern "C-unwind" fn concat2(_: u64, xs: u64) -> u64 {
    unsafe {
        let c = effect(concat2_end, &[xs]);
        dec(xs);
        c
    }
}

extern "C-unwind" fn concat2_end(f: u64, ys: u64) -> u64 {
    unsafe {
        let r = share(&[elems(cap(f, 0)), elems(ys)].concat());
        dec(ys);
        r
    }
}

/// `go(bot, top)` of `traverseArrayImpl`: the traversal of `es[bot..top]`, owned.
unsafe fn traverse_go(ap: u64, mp: u64, pu: u64, f: u64, es: &[u64], bot: usize, top: usize) -> u64 {
    match top - bot {
        0 => {
            let e = own(&[]);
            let r = apply1(pu, e);
            dec(e);
            r
        }
        1 => {
            let fx = apply1(f, es[bot]);
            let c = effect(arr1, &[]);
            let r = apply2(mp, c, fx);
            dec(c);
            dec(fx);
            r
        }
        2 => {
            let c = effect(arr2, &[]);
            let fa = apply1(f, es[bot]);
            let m = apply2(mp, c, fa);
            dec(c);
            dec(fa);
            let fb = apply1(f, es[bot + 1]);
            let r = apply2(ap, m, fb);
            dec(m);
            dec(fb);
            r
        }
        3 => {
            let c = effect(arr3, &[]);
            let fa = apply1(f, es[bot]);
            let m = apply2(mp, c, fa);
            dec(c);
            dec(fa);
            let fb = apply1(f, es[bot + 1]);
            let m2 = apply2(ap, m, fb);
            dec(m);
            dec(fb);
            let fc = apply1(f, es[bot + 2]);
            let r = apply2(ap, m2, fc);
            dec(m2);
            dec(fc);
            r
        }
        n => {
            let pivot = bot + (n / 4) * 2;
            let g1 = traverse_go(ap, mp, pu, f, es, bot, pivot);
            let c = effect(concat2, &[]);
            let m = apply2(mp, c, g1);
            dec(c);
            dec(g1);
            let g2 = traverse_go(ap, mp, pu, f, es, pivot, top);
            let r = apply2(ap, m, g2);
            dec(m);
            dec(g2);
            r
        }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_traverse(ap: u64, mp: u64, pu: u64, f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    traverse_go(ap, mp, pu, f, es, 0, es.len())
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_unfoldr(is_nothing: u64, from_just: u64, fst: u64, snd: u64, f: u64, b: u64) -> u64 {
    let mut out = vec![];
    let mut v = borrowed(b);
    loop {
        let m = apply1(f, v);
        dec(v);
        if truthy(is_nothing, m) { dec(m); break }
        let t = apply1(from_just, m);
        dec(m);
        out.push(apply1(fst, t));
        v = apply1(snd, t);
        dec(t);
    }
    own(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_unfoldr1(is_nothing: u64, from_just: u64, fst: u64, snd: u64, f: u64, b: u64) -> u64 {
    let mut out = vec![];
    let mut v = borrowed(b);
    loop {
        let t = apply1(f, v);
        dec(v);
        out.push(apply1(fst, t));
        let m = apply1(snd, t);
        dec(t);
        if truthy(is_nothing, m) { dec(m); break }
        v = apply1(from_just, m);
        dec(m);
    }
    own(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_map_with_index(f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let p = new_arr(es.len());
    for (i, &x) in es.iter().enumerate() { *p.add(2 + i) = apply2(f, imm(i as i64), x) }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_arr_apply(fs: u64, xs: u64) -> u64 {
    let (fs, xs) = (elems(fs), elems(xs));
    let p = new_arr(fs.len() * xs.len());
    let mut k = 0;
    for &f in fs {
        for &x in xs { *p.add(2 + k) = apply1(f, x); k += 1 }
    }
    p as u64
}

/// A mutable array's buffer: `[header][length, raw][capacity, raw][elements...]`. Slots past the length hold
/// UNIT, so that releasing the buffer finds only immediates there.
unsafe fn buffer(cap: usize) -> *mut u64 {
    let p = rt_alloc(STA, 2 + cap as u64);
    *p.add(1) = 0;
    *p.add(2) = cap as u64;
    for i in 0..cap { *p.add(3 + i) = UNIT }
    p
}

unsafe fn len(s: *mut u64) -> usize { *s.add(1) as usize }

unsafe fn slots<'a>(s: *mut u64) -> &'a mut [u64] { std::slice::from_raw_parts_mut(s.add(3), len(s)) }

unsafe fn cell(w: u64) -> *mut u64 { *(w as *mut u64).add(1) as *mut u64 }

unsafe fn wrap(s: *mut u64) -> u64 {
    let w = rt_alloc(STW, 1);
    *w.add(1) = s as u64;
    w as u64
}

/// The buffer of `w` with room for `extra` more elements. Growing moves the elements into a larger buffer and
/// points `w` at it.
unsafe fn reserve(w: u64, extra: usize) -> *mut u64 {
    let s = cell(w);
    let (n, cap) = (len(s), *s.add(2) as usize);
    if n + extra <= cap { return s }
    let t = buffer((n + extra).max(2 * cap).max(4));
    *t.add(1) = n as u64;
    std::ptr::copy_nonoverlapping(s.add(3), t.add(3), n);
    rt_free_raw(s);
    *(w as *mut u64).add(1) = t as u64;
    t
}

/// A buffer holding copies of the borrowed `xs`.
unsafe fn copy_buffer(xs: &[u64]) -> *mut u64 {
    let s = buffer(xs.len());
    *s.add(1) = xs.len() as u64;
    for (i, &x) in xs.iter().enumerate() { inc(x); *s.add(3 + i) = x }
    s
}

unsafe fn append(w: u64, xs: &[u64]) -> u64 {
    let s = reserve(w, xs.len());
    let n = len(s);
    for (i, &x) in xs.iter().enumerate() { inc(x); *s.add(3 + n + i) = x }
    *s.add(1) = (n + xs.len()) as u64;
    stored(w, xs);
    imm((n + xs.len()) as i64)
}

/// The wrapper `w` now holds `xs`: buffers it for the cycle collector when one of them is a cell.
unsafe fn stored(w: u64, xs: &[u64]) {
    if let Some(&x) = xs.iter().find(|&&x| x & 1 == 0) { crate::cycle::candidate(w, x) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_new(_: u64) -> u64 { wrap(buffer(0)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_thaw(xs: u64) -> u64 { wrap(copy_buffer(elems(xs))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_clone(w: u64) -> u64 { wrap(copy_buffer(slots(cell(w)))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_freeze(w: u64) -> u64 { share(slots(cell(w))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_length(w: u64) -> u64 { imm(len(cell(w)) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_peek(just: u64, nothing: u64, i: u64, w: u64) -> u64 {
    let s = cell(w);
    match usize::try_from(i as i64 >> 1).ok().filter(|&k| k < len(s)) {
        Some(k) => apply1(just, slots(s)[k]),
        None => none(nothing),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_poke(i: u64, a: u64, w: u64) -> u64 {
    let s = cell(w);
    match usize::try_from(i as i64 >> 1).ok().filter(|&k| k < len(s)) {
        Some(k) => {
            let old = std::mem::replace(&mut slots(s)[k], borrowed(a));
            dec(old);
            crate::cycle::candidate(w, a);
            TRUE
        }
        None => FALSE,
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_push(a: u64, w: u64) -> u64 { append(w, std::slice::from_ref(&a)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_push_all(as_: u64, w: u64) -> u64 { append(w, elems(as_)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_pop(just: u64, nothing: u64, w: u64) -> u64 {
    let s = cell(w);
    let n = len(s);
    if n == 0 { return none(nothing) }
    *s.add(1) = (n - 1) as u64;
    some(just, std::mem::replace(&mut *s.add(3 + n - 1), UNIT))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_shift(just: u64, nothing: u64, w: u64) -> u64 {
    let s = cell(w);
    let n = len(s);
    if n == 0 { return none(nothing) }
    let x = *s.add(3);
    std::ptr::copy(s.add(4), s.add(3), n - 1);
    *s.add(3 + n - 1) = UNIT;
    *s.add(1) = (n - 1) as u64;
    some(just, x)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_unshift_all(as_: u64, w: u64) -> u64 {
    let xs = elems(as_);
    let s = reserve(w, xs.len());
    let n = len(s);
    std::ptr::copy(s.add(3), s.add(3 + xs.len()), n);
    for (i, &x) in xs.iter().enumerate() { inc(x); *s.add(3 + i) = x }
    *s.add(1) = (n + xs.len()) as u64;
    stored(w, xs);
    imm((n + xs.len()) as i64)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_splice(i: u64, count: u64, bs: u64, w: u64) -> u64 {
    let n = len(cell(w)) as i64;
    let i = i as i64 >> 1;
    let start = (if i < 0 { (n + i).max(0) } else { i.min(n) }) as usize;
    let dc = ((count as i64 >> 1).max(0) as usize).min(n as usize - start);
    let el = slots(cell(w));
    let removed = el[start..start + dc].to_vec();
    let tail = el[start + dc..].to_vec();
    el[start..].fill(UNIT);
    *cell(w).add(1) = start as u64;
    let ins = elems(bs);
    let t = reserve(w, ins.len() + tail.len());
    let mut k = start;
    for &b in ins { inc(b); *t.add(3 + k) = b; k += 1 }
    for &x in &tail { *t.add(3 + k) = x; k += 1 }
    *t.add(1) = k as u64;
    stored(w, ins);
    own(&removed)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_sort_by(cmp: u64, fo: u64, w: u64) -> u64 {
    let mut v = slots(cell(w)).to_vec();
    sort_words(cmp, fo, &mut v);
    slots(cell(w)).copy_from_slice(&v);
    inc(w);
    w
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_to_assoc(w: u64) -> u64 {
    let v: Vec<u64> = slots(cell(w)).iter().enumerate().map(|(i, &x)| {
        let r = rt_alloc(REC, 4);
        *r.add(1) = label::VALUE;
        *r.add(2) = borrowed(x);
        *r.add(3) = label::INDEX;
        *r.add(4) = imm(i as i64);
        r as u64
    }).collect();
    own(&v)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_nea_foldr1(f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let n = es.len();
    let mut acc = borrowed(es[n - 1]);
    for &x in es[..n - 1].iter().rev() {
        let next = apply2(f, x, acc);
        dec(acc);
        acc = next;
    }
    acc
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_nea_foldl1(f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let mut acc = borrowed(es[0]);
    for &x in &es[1..] {
        let next = apply2(f, acc, x);
        dec(acc);
        acc = next;
    }
    acc
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_nea_traverse1(ap: u64, mp: u64, f: u64, xs: u64) -> u64 {
    let es = elems(xs);
    let n = es.len();
    let fin = effect(final_cell, &[]);
    let fx = apply1(f, es[n - 1]);
    let mut acc = apply2(mp, fin, fx);
    dec(fin);
    dec(fx);
    for &x in es[..n - 1].iter().rev() {
        let c = effect(cons_head, &[]);
        let fx = apply1(f, x);
        let m = apply2(mp, c, fx);
        dec(c);
        dec(fx);
        let next = apply2(ap, m, acc);
        dec(m);
        dec(acc);
        acc = next;
    }
    let lta = effect(list_to_array, &[]);
    let r = apply2(mp, lta, acc);
    dec(lta);
    dec(acc);
    r
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_peek_partial(i: u64, w: u64) -> u64 { borrowed(slots(cell(w))[(i as i64 >> 1) as usize]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_st_arr_poke_partial(i: u64, a: u64, w: u64) -> u64 {
    let slot = &mut slots(cell(w))[(i as i64 >> 1) as usize];
    let old = std::mem::replace(slot, borrowed(a));
    dec(old);
    crate::cycle::candidate(w, a);
    UNIT
}
