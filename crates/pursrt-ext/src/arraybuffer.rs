//! `Data.ArrayBuffer` (arraybuffer). An ArrayBuffer is the BUF cell a Node Buffer is, a DataView is a buffer view, and a
//! typed array is a view whose fourth word holds its element kind: Int8, Uint8, Uint8Clamped, Int16, Uint16, Int32,
//! Uint32, Float32, Float64, in that order. Elements are read and written in the byte order a DataView asks for, and
//! typed arrays are little-endian as on the hosts pursc targets. Integer elements are immediates, unsigned and float
//! elements are Numbers, as their PureScript types are.
use super::*;
use crate::buffer::{data, data_mut, int_of, new_buf, num_of, span, view};

const SIZES: [usize; 9] = [1, 1, 1, 2, 2, 4, 4, 4, 8];

fn kind_of(name: &str) -> usize {
    match name {
        "Int8" => 0,
        "Uint8" => 1,
        "Uint8Clamped" => 2,
        "Int16" => 3,
        "Uint16" => 4,
        "Int32" => 5,
        "Uint32" => 6,
        "Float32" => 7,
        "Float64" => 8,
        _ => throw("unknown element type"),
    }
}

/// The value of an element of `kind` from its bytes, which are little-endian when `little`.
unsafe fn read(kind: usize, b: &[u8], little: bool) -> u64 {
    let mut le = [0u8; 8];
    for (i, x) in b.iter().enumerate() {
        le[if little { i } else { b.len() - 1 - i }] = *x;
    }
    let raw = u64::from_le_bytes(le);
    match kind {
        0 => imm(raw as u8 as i8 as i64),
        1 | 2 => boxed_num(raw as u8 as f64),
        3 => imm(raw as u16 as i16 as i64),
        4 => boxed_num(raw as u16 as f64),
        5 => imm(raw as u32 as i32 as i64),
        6 => boxed_num(raw as u32 as f64),
        7 => boxed_num(f32::from_bits(raw as u32) as f64),
        _ => boxed_num(f64::from_bits(raw)),
    }
}

/// The little-endian bytes of `x` as an element of `kind`, wrapped as a typed array or DataView stores them.
unsafe fn encode(kind: usize, x: u64) -> [u8; 8] {
    match kind {
        0 | 3 | 5 => int_of(x).to_le_bytes(),
        2 => {
            let v = num_of(x);
            let c = if v.is_nan() { 0.0 } else { v.clamp(0.0, 255.0).round_ties_even() };
            (c as u64).to_le_bytes()
        }
        1 | 4 | 6 => {
            let v = num_of(x);
            let i = if v.is_finite() { v.trunc() as i64 } else { 0 };
            i.to_le_bytes()
        }
        7 => {
            let mut out = [0u8; 8];
            out[..4].copy_from_slice(&(num_of(x) as f32).to_le_bytes());
            out
        }
        _ => num_of(x).to_bits().to_le_bytes(),
    }
}

/// Stores element `x` of `kind` at byte `at` of `b`, in the byte order `little` names.
unsafe fn store(kind: usize, b: &mut [u8], at: usize, x: u64, little: bool) {
    let n = SIZES[kind];
    let le = encode(kind, x);
    for i in 0..n {
        b[at + i] = if little { le[i] } else { le[n - 1 - i] };
    }
}

/// A typed array or DataView over `buf`, which the view takes one reference to.
unsafe fn typed(buf: u64, off: usize, bytes: usize, kind: usize) -> u64 {
    let p = rt_alloc(BUFV, 4);
    *p.add(1) = buf;
    *p.add(2) = off as u64;
    *p.add(3) = bytes as u64;
    *p.add(4) = kind as u64;
    p as u64
}

unsafe fn kind(v: u64) -> usize { *(v as *const u64).add(4) as usize }

/// The element count of typed array `v`.
unsafe fn count(v: u64) -> usize { data(v).len() / SIZES[kind(v)] }

/// `start` and `end` as `slice` reads them: negative counts from the end, clamped to `[0, len]`.
fn bounds(len: usize, start: i64, end: i64) -> (usize, usize) {
    let at = |i: i64| if i < 0 { (len as i64 + i).max(0) as usize } else { (i as usize).min(len) };
    let s = at(start);
    (s, at(end).max(s))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ab_empty(n: u64, _: u64) -> u64 { new_buf(&[&vec![0u8; int_of(n) as usize][..]]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ab_byte_length(b: u64) -> u64 { imm(data(b).len() as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ab_slice(b: u64, s: u64, e: u64) -> u64 {
    let d = data(b);
    let (s, e) = bounds(d.len(), int_of(s), int_of(e));
    new_buf(&[&d[s..e]])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_dv_whole(b: u64) -> u64 { view(b, 0, data(b).len()) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_dv_remainder(b: u64, i: u64, _: u64) -> u64 {
    let (i, n) = (int_of(i) as usize, data(b).len());
    if i > n { throw("Invalid DataView offset") }
    view(b, i, n)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_dv_part(b: u64, i: u64, len: u64, _: u64) -> u64 {
    let (i, n) = (int_of(i) as usize, int_of(len) as usize);
    if i + n > data(b).len() { throw("Invalid DataView length") }
    view(b, i, i + n)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_view_buffer(v: u64) -> u64 {
    let (cell, _, _) = span(v);
    inc(cell);
    cell
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_view_byte_offset(v: u64) -> u64 { imm(span(v).1 as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_view_byte_length(v: u64) -> u64 { imm(data(v).len() as i64) }

/// The element kind and byte order a DataView's `{ functionName, littleEndian, ... }` record asks for.
unsafe fn spec_of(spec: u64, table: u64) -> (usize, bool) {
    let name = Own(named(spec, "functionName", table));
    let little = Own(named(spec, "littleEndian", table));
    (kind_of(&text(name.raw())[3..]), little.raw() == TRUE)
}

unsafe fn named(r: u64, name: &str, table: u64) -> u64 {
    let key = Own(new_str(&[name.as_bytes()]));
    rt_record_get(key.raw(), r, table)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_dv_getter(spec: u64, v: u64, o: u64, _: u64, table: u64) -> u64 {
    let (k, little) = spec_of(spec, table);
    let (o, d) = (int_of(o) as usize, data(v));
    if o + SIZES[k] > d.len() { return NULLISH }
    read(k, &d[o..o + SIZES[k]], little)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_dv_setter(spec: u64, v: u64, o: u64, x: u64, _: u64, table: u64) -> u64 {
    let (k, little) = spec_of(spec, table);
    let (o, d) = (int_of(o) as usize, data_mut(v));
    if o + SIZES[k] > d.len() { return FALSE }
    store(k, d, o, x, little);
    TRUE
}

unsafe fn make(a: u64, mb: u64, mc: u64, k: usize) -> u64 {
    let size = SIZES[k];
    if (a & 1) == 1 {
        let n = int_of(a) as usize;
        return typed(new_buf(&[&vec![0u8; n * size][..]]), 0, n * size, k);
    }
    if tag(a as *mut u64) == ARR {
        let xs = elems(a);
        let buf = new_buf(&[&vec![0u8; xs.len() * size][..]]);
        for (i, &x) in xs.iter().enumerate() {
            store(k, data_mut(buf), i * size, x, true);
        }
        return typed(buf, 0, xs.len() * size, k);
    }
    let total = data(a).len();
    let (off, avail) = if mb == NULLISH { (0, total / size) } else {
        let off = total.min(int_of(mb) as usize);
        (off, (total - off) / size)
    };
    let n = if mb == NULLISH || mc == NULLISH { avail } else { avail.min(int_of(mc) as usize) };
    inc(a);
    typed(a, off, n * size, k)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_int8_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 0) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_uint8_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 1) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_uint8_clamped_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 2) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_int16_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 3) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_uint16_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 4) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_int32_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 5) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_uint32_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 6) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_float32_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 7) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_new_float64_array(a: u64, mb: u64, mc: u64, _: u64) -> u64 { make(a, mb, mc, 8) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_typed_length(v: u64) -> u64 { imm(count(v) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_typed_at(v: u64, i: u64, _: u64) -> u64 {
    let (k, i) = (kind(v), int_of(i));
    if i < 0 || i as usize >= count(v) { return NULLISH }
    let size = SIZES[k];
    let at = i as usize * size;
    read(k, &data(v)[at..at + size], true)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_typed_set(v: u64, at: u64, src: u64, _: u64) -> u64 {
    let (k, at) = (kind(v), int_of(at) as usize);
    if tag(src as *mut u64) == ARR {
        for (j, &x) in elems(src).iter().enumerate() {
            store(k, data_mut(v), (at + j) * SIZES[k], x, true);
        }
    } else {
        let sk = kind(src);
        for j in 0..count(src) {
            let x = read(sk, &data(src)[j * SIZES[sk]..(j + 1) * SIZES[sk]], true);
            store(k, data_mut(v), (at + j) * SIZES[k], x, true);
            dec(x);
        }
    }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_typed_to_array(v: u64, _: u64) -> u64 {
    let n = count(v);
    let p = rt_alloc(ARR, 1 + n as u64);
    *p.add(1) = n as u64;
    for i in 0..n {
        let size = SIZES[kind(v)];
        *p.add(2 + i) = read(kind(v), &data(v)[i * size..(i + 1) * size], true);
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_typed_sub_array(v: u64, s: u64, e: u64) -> u64 {
    let (k, size) = (kind(v), SIZES[kind(v)]);
    let (s, e) = bounds(count(v), int_of(s), int_of(e));
    let (cell, off, _) = span(v);
    inc(cell);
    typed(cell, off + s * size, (e - s) * size, k)
}

/// `Data.UInt` (uint): a UInt is a Number holding an unsigned 32-bit integer, so `from` is `>>> 0` and `toInt` is `| 0`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uint_from(x: u64) -> u64 {
    let v = if (x & 1) == 1 { int_of(x) as f64 } else { num_of(x) };
    boxed_num(if v.is_finite() { (v.trunc() as i64 as u32) as f64 } else { 0.0 })
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uint_to_int(u: u64) -> u64 {
    let v = num_of(u);
    imm(if v.is_finite() { (v.trunc() as i64 as u32) as i32 as i64 } else { 0 })
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uint_to_string(u: u64) -> u64 { new_str(&[(num_of(u) as u64).to_string().as_bytes()]) }
