//! JavaScript strings of UTF-16 code units. A string is one-byte (`STR`, every unit below 256, one byte each) or
//! two-byte (`WSTR`, UTF-16 units). A string with a unit of 256 or more is always two-byte, so equal strings have
//! the same width. Cells are `[header][length][capacity][units...]`, with lengths and capacities in units.
use super::*;
use std::borrow::Cow;

const DOLLAR: u16 = b'$' as u16;

/// The units of a string, borrowed. `Char` is a Char immediate in a String position, which `unsafeCoerce` from Char
/// to String produces: JavaScript coerces it to a one-unit string, so the string operations read it as one.
pub(crate) enum Units<'a> { Narrow(&'a [u8]), Wide(&'a [u16]), Char(u16) }

impl Units<'_> {
    #[inline(always)]
    pub(crate) fn len(&self) -> usize { match self { Units::Narrow(b) => b.len(), Units::Wide(w) => w.len(), Units::Char(_) => 1 } }
    pub(crate) fn at(&self, i: usize) -> u16 {
        match self {
            Units::Narrow(b) => b[i] as u16,
            Units::Wide(w) => w[i],
            Units::Char(c) => { assert!(i == 0, "unit index past a coerced Char"); *c }
        }
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = u16> + '_ { (0..self.len()).map(move |i| self.at(i)) }
    pub(crate) fn to_vec(&self) -> Vec<u16> { self.iter().collect() }
    #[inline(always)]
    fn is_wide(&self) -> bool { matches!(self, Units::Wide(_)) }
}

#[inline(always)]
pub(crate) unsafe fn units<'a>(s: u64) -> Units<'a> {
    if s & 1 == 1 { return Units::Char((s >> 1) as u16) }
    let p = s as *mut u64;
    let (n, d) = (*p.add(1) as usize, p.add(3) as *const u8);
    if tag(p) == WSTR { Units::Wide(std::slice::from_raw_parts(d as *const u16, n)) } else { Units::Narrow(std::slice::from_raw_parts(d, n)) }
}

/// The string as text, with each lone surrogate as U+FFFD (what Node prints).
pub(crate) unsafe fn text(s: u64) -> String {
    match units(s) {
        Units::Narrow(b) => b.iter().map(|&c| c as char).collect(),
        Units::Wide(w) => char::decode_utf16(w.iter().copied()).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect(),
        Units::Char(c) => char::decode_utf16([c]).map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER)).collect(),
    }
}

/// The string as UTF-8, borrowed when it is ASCII.
pub(crate) unsafe fn utf8<'a>(s: u64) -> Cow<'a, [u8]> {
    match units(s) {
        Units::Narrow(b) if b.is_ascii() => Cow::Borrowed(b),
        _ => Cow::Owned(text(s).into_bytes()),
    }
}

#[inline(always)]
unsafe fn cell(wide: bool, cap: usize) -> *mut u64 {
    let words = ((1 + wide as usize) * cap).div_ceil(8);
    let p = rt_alloc(if wide { WSTR } else { STR }, 2 + words as u64);
    *p.add(2) = (words * if wide { 4 } else { 8 }) as u64;
    p
}

/// Writes `src` at unit `at` of `p`, narrowing each unit when `wide` is false.
#[inline(always)]
unsafe fn put(p: *mut u64, wide: bool, at: usize, src: &Units) {
    let d = p.add(3);
    match (wide, src) {
        (true, Units::Wide(w)) => std::ptr::copy_nonoverlapping(w.as_ptr(), (d as *mut u16).add(at), w.len()),
        (false, Units::Narrow(b)) => std::ptr::copy_nonoverlapping(b.as_ptr(), (d as *mut u8).add(at), b.len()),
        (true, _) => for i in 0..src.len() { *(d as *mut u16).add(at + i) = src.at(i) },
        (false, _) => for i in 0..src.len() { *(d as *mut u8).add(at + i) = src.at(i) as u8 },
    }
}

pub(crate) unsafe fn from_units(u: &[u16]) -> u64 {
    let wide = u.iter().any(|&c| c > 255);
    let p = cell(wide, u.len());
    *p.add(1) = u.len() as u64;
    put(p, wide, 0, &Units::Wide(u));
    p as u64
}

#[inline(always)]
unsafe fn from_bytes(b: &[u8]) -> u64 {
    let p = cell(false, b.len());
    *p.add(1) = b.len() as u64;
    put(p, false, 0, &Units::Narrow(b));
    p as u64
}

/// A string from UTF-8 bytes; invalid sequences become U+FFFD.
pub(crate) unsafe fn new_str(parts: &[&[u8]]) -> u64 {
    if parts.iter().all(|p| p.is_ascii()) {
        let total: usize = parts.iter().map(|p| p.len()).sum();
        let p = cell(false, total);
        *p.add(1) = total as u64;
        let mut dst = p.add(3) as *mut u8;
        for &part in parts {
            std::ptr::copy_nonoverlapping(part.as_ptr(), dst, part.len());
            dst = dst.add(part.len());
        }
        return p as u64;
    }
    let b: Cow<[u8]> = if parts.len() == 1 { Cow::Borrowed(parts[0]) } else { Cow::Owned(parts.concat()) };
    from_units(&String::from_utf8_lossy(&b).encode_utf16().collect::<Vec<_>>())
}

/// A substring; `to` is at least `from`, both within the string.
pub(crate) unsafe fn sub(s: u64, from: usize, to: usize) -> u64 {
    let to = to.max(from);
    match units(s) {
        Units::Narrow(b) => from_bytes(&b[from..to]),
        Units::Wide(w) => from_units(&w[from..to]),
        Units::Char(c) => from_units(&[c][from..to]),
    }
}

pub(crate) unsafe fn array(xs: &[u64]) -> u64 {
    let p = rt_alloc(ARR, 1 + xs.len() as u64);
    *p.add(1) = xs.len() as u64;
    std::ptr::copy_nonoverlapping(xs.as_ptr(), p.add(2), xs.len());
    p as u64
}

/// An Int or Char argument, which is an immediate.
fn num(v: u64) -> i64 { v as i64 >> 1 }

pub(crate) fn throw(msg: &str) -> ! {
    unsafe {
        let s = new_str(&[msg.as_bytes()]);
        let err = crate::aff::rt_error(s);
        dec(s);
        crate::effect::throw(err)
    }
}

/// `just x` or `nothing`, where `just` and `nothing` are borrowed.
pub(crate) unsafe fn maybe(just: u64, nothing: u64, x: Option<u64>) -> u64 {
    match x {
        Some(v) => { inc(just); rt_apply(just, v) }
        None => { inc(nothing); nothing }
    }
}

unsafe fn same(h: &Units, at: usize, n: &Units) -> bool { at + n.len() <= h.len() && (0..n.len()).all(|k| h.at(at + k) == n.at(k)) }

fn find(h: &Units, n: &Units, from: usize) -> Option<usize> { (from..=h.len()).find(|&i| unsafe { same(h, i, n) }) }

fn rfind(h: &Units, n: &Units, from: usize) -> Option<usize> { (0..=from.min(h.len())).rev().find(|&i| unsafe { same(h, i, n) }) }

pub(crate) unsafe fn append_slices(a: u64, rest_vals: &[u64], rest: &[Units]) -> u64 {
    let ua = units(a);
    let n = ua.len() + rest.iter().map(Units::len).sum::<usize>();
    let wide = ua.is_wide() || rest.iter().any(Units::is_wide);
    let p = a as *mut u64;
    let unique = a & 1 == 0 && *(p as *mut u32) == 1;
    let aliases = rest_vals.contains(&a);
    if unique && !aliases && *p.add(2) as usize >= n && (tag(p) == WSTR || !wide) {
        let mut at = ua.len();
        for u in rest {
            put(p, tag(p) == WSTR, at, u);
            at += u.len();
        }
        *p.add(1) = n as u64;
        return a;
    }
    let q = cell(wide, if unique { 2 * n } else { n });
    *q.add(1) = n as u64;
    put(q, wide, 0, &ua);
    let mut at = ua.len();
    for u in rest {
        put(q, wide, at, u);
        at += u.len();
    }
    dec(a);
    q as u64
}

/// `a <> b`. A unique left string with room is extended in place (widened when `b` is two-byte and `a` is not,
/// which needs a new cell); otherwise the result gets double the room when `a` is unique, so repeated appends to
/// one string are amortized linear.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_append(a: u64, b: u64) -> u64 {
    append_slices(a, &[b], &[units(b)])
}

/// `a <> b <> c`: appends two strings onto `a` in a single allocation or in-place extension.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_append3(a: u64, b: u64, c: u64) -> u64 {
    append_slices(a, &[b, c], &[units(b), units(c)])
}

/// Boolean immediate.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_eq(a: u64, b: u64) -> u64 {
    if a == b { return 3 }
    let eq = match (units(a), units(b)) {
        (Units::Narrow(x), Units::Narrow(y)) => x == y,
        (Units::Wide(x), Units::Wide(y)) => x == y,
        (x, y) => x.len() == y.len() && x.iter().eq(y.iter()),
    };
    if eq { 3 } else { 1 }
}

/// -1, 0 or 1 by unit order, which is JavaScript's string order.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_cmp(a: u64, b: u64) -> i64 {
    if a == b { return 0 }
    if (a | b) & 1 == 0 {
        let (pa, pb) = (a as *const u64, b as *const u64);
        if ((*pa >> 32) & 0xFFFF) == STR && ((*pb >> 32) & 0xFFFF) == STR {
            let sa = std::slice::from_raw_parts(pa.add(3) as *const u8, *pa.add(1) as usize);
            let sb = std::slice::from_raw_parts(pb.add(3) as *const u8, *pb.add(1) as usize);
            return sa.cmp(sb) as i64;
        }
    }
    match (units(a), units(b)) {
        (Units::Narrow(x), Units::Narrow(y)) => x.cmp(y) as i64,
        (x, y) => x.iter().cmp(y.iter()) as i64,
    }
}

/// Escapes as Prelude's `showStringImpl`: named escapes, other control characters in decimal,
/// followed by `\&` when a digit comes next.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_show_str(s: u64) -> u64 {
    let u = units(s);
    let mut out = vec![b'"' as u16];
    for i in 0..u.len() {
        let c = u.at(i);
        match c {
            0x22 | 0x5C => out.extend([0x5C, c]),
            7 => out.extend("\\a".encode_utf16()),
            8 => out.extend("\\b".encode_utf16()),
            12 => out.extend("\\f".encode_utf16()),
            10 => out.extend("\\n".encode_utf16()),
            13 => out.extend("\\r".encode_utf16()),
            9 => out.extend("\\t".encode_utf16()),
            11 => out.extend("\\v".encode_utf16()),
            0..=31 | 127 => {
                out.extend(format!("\\{c}").encode_utf16());
                if i + 1 < u.len() && (0x30..=0x39).contains(&u.at(i + 1)) { out.extend("\\&".encode_utf16()) }
            }
            _ => out.push(c),
        }
    }
    out.push(b'"' as u16);
    from_units(&out)
}

/// A Char in quotes, as Prelude's `showCharImpl`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_show_char(c: u64) -> u64 {
    let c = num(c) as u16;
    let mut out: Vec<u16> = vec![b'\'' as u16];
    if c < 0x20 || c == 0x7F {
        match c {
            7 => out.extend("\\a".encode_utf16()),
            8 => out.extend("\\b".encode_utf16()),
            12 => out.extend("\\f".encode_utf16()),
            10 => out.extend("\\n".encode_utf16()),
            13 => out.extend("\\r".encode_utf16()),
            9 => out.extend("\\t".encode_utf16()),
            11 => out.extend("\\v".encode_utf16()),
            _ => out.extend(format!("\\{c}").encode_utf16()),
        }
    } else if c == 0x27 || c == 0x5C {
        out.extend([0x5C, c]);
    } else {
        out.push(c);
    }
    out.push(b'\'' as u16);
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_length(s: u64) -> u64 { imm(units(s).len() as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_count_prefix(p: u64, s: u64) -> u64 {
    let u = units(s);
    let mut i = 0;
    while i < u.len() {
        inc(p);
        if rt_apply(p, imm(u.at(i) as i64)) != 3 { break }
        i += 1;
    }
    imm(i as i64)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_char_at(just: u64, nothing: u64, i: u64, s: u64) -> u64 {
    let (u, i) = (units(s), num(i));
    maybe(just, nothing, (0 <= i && (i as usize) < u.len()).then(|| imm(u.at(i as usize) as i64)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_to_char(just: u64, nothing: u64, s: u64) -> u64 {
    let u = units(s);
    maybe(just, nothing, (u.len() == 1).then(|| imm(u.at(0) as i64)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_index_of(just: u64, nothing: u64, pat: u64, s: u64) -> u64 {
    maybe(just, nothing, find(&units(s), &units(pat), 0).map(|i| imm(i as i64)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_index_of_from(just: u64, nothing: u64, pat: u64, start: u64, s: u64) -> u64 {
    let (h, from) = (units(s), num(start));
    let found = (0 <= from && from as usize <= h.len()).then(|| find(&h, &units(pat), from as usize)).flatten();
    maybe(just, nothing, found.map(|i| imm(i as i64)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_last_index_of(just: u64, nothing: u64, pat: u64, s: u64) -> u64 {
    let h = units(s);
    maybe(just, nothing, rfind(&h, &units(pat), h.len()).map(|i| imm(i as i64)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_last_index_of_from(just: u64, nothing: u64, pat: u64, start: u64, s: u64) -> u64 {
    let h = units(s);
    let from = num(start).clamp(0, h.len() as i64) as usize;
    maybe(just, nothing, rfind(&h, &units(pat), from).map(|i| imm(i as i64)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_take(n: u64, s: u64) -> u64 {
    let len = units(s).len();
    sub(s, 0, num(n).clamp(0, len as i64) as usize)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_drop(n: u64, s: u64) -> u64 {
    let len = units(s).len();
    sub(s, num(n).clamp(0, len as i64) as usize, len)
}

/// `slice`: a negative index counts from the end, and each index is clamped to the string.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_slice(b: u64, e: u64, s: u64) -> u64 {
    let len = units(s).len() as i64;
    let rel = |i: i64| if i < 0 { (len + i).max(0) } else { i.min(len) } as usize;
    sub(s, rel(num(b)), rel(num(e)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_split_at(i: u64, s: u64) -> u64 {
    let len = units(s).len();
    let k = num(i).clamp(0, len as i64) as usize;
    let r = rt_alloc(REC, 4);
    *r.add(1) = label::BEFORE;
    *r.add(2) = sub(s, 0, k);
    *r.add(3) = label::AFTER;
    *r.add(4) = sub(s, k, len);
    r as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_singleton(c: u64) -> u64 { from_units(&[num(c) as u16]) }

/// `xs.join(separator)` over an array of strings, as Show.Generic's `intercalate`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_intercalate(sep: u64, xs: u64) -> u64 {
    let sep = utf8(sep).into_owned();
    let parts: Vec<Vec<u8>> = crate::array::elems(xs).iter().map(|&x| utf8(x).into_owned()).collect();
    new_str(&[&parts.join(&sep[..])])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_char_from_code(c: u64) -> u64 { imm(num(c) as u16 as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_from_chars(xs: u64) -> u64 {
    let u: Vec<u16> = crate::array::elems(xs).iter().map(|&c| num(c) as u16).collect();
    from_units(&u)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_to_chars(s: u64) -> u64 {
    let cs: Vec<u64> = units(s).iter().map(|c| imm(c as i64)).collect();
    array(&cs)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_unsafe_char_at(i: u64, s: u64) -> u64 {
    let (u, i) = (units(s), num(i));
    if 0 <= i && (i as usize) < u.len() { imm(u.at(i as usize) as i64) } else { throw("Data.String.Unsafe.charAt: Invalid index.") }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_unsafe_char(s: u64) -> u64 {
    let u = units(s);
    if u.len() == 1 { imm(u.at(0) as i64) } else { throw("Data.String.Unsafe.char: Expected string of length 1.") }
}

/// Appends the UTF-16 units of code point `cp`, which `String.fromCodePoint` accepts.
fn encode(cp: i64, out: &mut Vec<u16>) {
    match cp {
        0..=0xFFFF => out.push(cp as u16),
        0x10000..=0x10FFFF => {
            let c = cp - 0x10000;
            out.push(0xD800 | (c >> 10) as u16);
            out.push(0xDC00 | (c & 0x3FF) as u16);
        }
        _ => throw("RangeError: Invalid code point"),
    }
}

/// A code point at unit `i` and the number of units it takes; a lone surrogate is a code point of its own.
fn code_point_at(u: &Units, i: usize) -> (i64, usize) {
    let c = u.at(i);
    if (0xD800..0xDC00).contains(&c) && i + 1 < u.len() && (0xDC00..0xE000).contains(&u.at(i + 1)) {
        ((c as i64 - 0xD800) * 0x400 + (u.at(i + 1) as i64 - 0xDC00) + 0x10000, 2)
    } else {
        (c as i64, 1)
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_from_code_point(_: u64, cp: u64) -> u64 {
    let mut out = vec![];
    encode(num(cp), &mut out);
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_from_code_points(_: u64, xs: u64) -> u64 {
    let mut out = vec![];
    for &cp in crate::array::elems(xs) { encode(num(cp), &mut out) }
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_to_code_points(_: u64, _: u64, s: u64) -> u64 {
    let u = units(s);
    let mut cps = vec![];
    let mut i = 0;
    while i < u.len() {
        let (cp, w) = code_point_at(&u, i);
        cps.push(imm(cp));
        i += w;
    }
    array(&cps)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_take_code_points(_: u64, n: u64, s: u64) -> u64 {
    let u = units(s);
    let (mut i, mut k) = (0, 0);
    while i < u.len() && k < num(n) {
        i += code_point_at(&u, i).1;
        k += 1;
    }
    sub(s, 0, i)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_code_point_at0(_: u64, s: u64) -> u64 { imm(code_point_at(&units(s), 0).0) }

/// `codePointAt`: the index counts code points, but it is checked against the length in units.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_code_point_at(_: u64, just: u64, nothing: u64, _: u64, index: u64, s: u64) -> u64 {
    let (u, idx) = (units(s), num(index));
    if idx < 0 || idx as usize >= u.len() { return maybe(just, nothing, None) }
    let (mut i, mut k) = (0, 0);
    while i < u.len() {
        let (cp, w) = code_point_at(&u, i);
        if k == idx { return maybe(just, nothing, Some(imm(cp))) }
        k += 1;
        i += w;
    }
    maybe(just, nothing, None)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_count_code_points(_: u64, _: u64, p: u64, s: u64) -> u64 {
    let u = units(s);
    let (mut i, mut k) = (0, 0);
    while i < u.len() {
        let (cp, w) = code_point_at(&u, i);
        inc(p);
        if rt_apply(p, imm(cp)) != 3 { break }
        k += 1;
        i += w;
    }
    imm(k)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_locale_compare(lt: u64, eq: u64, gt: u64, a: u64, b: u64) -> u64 {
    let r = match units(a).iter().cmp(units(b).iter()) {
        std::cmp::Ordering::Less => lt,
        std::cmp::Ordering::Equal => eq,
        std::cmp::Ordering::Greater => gt,
    };
    inc(r);
    r
}

/// The text of `replacement` with `$$`, `$&`, `` $` `` and `$'` expanded for a match at `m` of `mlen` units.
fn expand(out: &mut Vec<u16>, rep: &[u16], u: &[u16], m: usize, mlen: usize) {
    let mut k = 0;
    while k < rep.len() {
        if rep[k] == DOLLAR && k + 1 < rep.len() {
            match rep[k + 1] {
                0x24 => out.push(DOLLAR),
                0x26 => out.extend(&u[m..m + mlen]),
                0x60 => out.extend(&u[..m]),
                0x27 => out.extend(&u[m + mlen..]),
                _ => { out.push(DOLLAR); k += 1; continue }
            }
            k += 2;
        } else {
            out.push(rep[k]);
            k += 1;
        }
    }
}

/// Start indices of the matches of `p` in `u`: the first one, or all of them, which for an empty pattern are
/// every index.
fn occurrences(u: &[u16], p: &[u16], all: bool) -> Vec<usize> {
    let (mut at, mut i) = (vec![], 0);
    while i <= u.len() {
        if u.len() - i >= p.len() && u[i..i + p.len()] == *p {
            at.push(i);
            if !all { break }
            i += p.len().max(1);
        } else {
            i += 1;
        }
    }
    at
}

unsafe fn replace(pat: u64, rep: u64, s: u64, all: bool) -> u64 {
    let (p, r, u) = (units(pat).to_vec(), units(rep).to_vec(), units(s).to_vec());
    let mut out = vec![];
    let mut last = 0;
    for m in occurrences(&u, &p, all) {
        out.extend(&u[last..m]);
        expand(&mut out, &r, &u, m, p.len());
        last = m + p.len();
    }
    out.extend(&u[last..]);
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_replace(pat: u64, rep: u64, s: u64) -> u64 { replace(pat, rep, s, false) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_replace_all(pat: u64, rep: u64, s: u64) -> u64 { replace(pat, rep, s, true) }

#[inline(always)]
unsafe fn array_from_iter(n: usize, it: impl Iterator<Item = u64>) -> u64 {
    let arr = rt_alloc(ARR, 1 + n as u64);
    *arr.add(1) = n as u64;
    for (i, item) in it.enumerate() { *arr.add(2 + i) = item }
    arr as u64
}

fn for_each_part<T: Copy + PartialEq>(hay: &[T], sp: &[T], mut emit: impl FnMut(&[T]) -> bool) {
    if sp.is_empty() {
        for c in hay {
            if !emit(std::slice::from_ref(c)) { return; }
        }
        return;
    }
    if sp.len() == 1 {
        for part in hay.split(|&c| c == sp[0]) {
            if !emit(part) { return; }
        }
        return;
    }
    let first = sp[0];
    let (mut start, mut i) = (0, 0);
    while i + sp.len() <= hay.len() {
        if hay[i] == first && hay[i..i + sp.len()] == *sp {
            if !emit(&hay[start..i]) { return; }
            i += sp.len();
            start = i;
        } else {
            i += 1;
        }
    }
    emit(&hay[start..]);
}

unsafe fn split_slice<T: Copy + PartialEq>(hay: &[T], sp: &[T], mut mk: impl FnMut(&[T]) -> u64) -> u64 {
    if sp.is_empty() {
        return array_from_iter(hay.len(), hay.iter().map(|c| mk(std::slice::from_ref(c))));
    }
    if sp.len() == 1 {
        let sep = sp[0];
        if hay.len() <= 256 {
            let mut parts = [&hay[..0]; 16];
            let mut n = 0usize;
            for part in hay.split(|&c| c == sep) {
                if n == parts.len() { break; }
                parts[n] = part;
                n += 1;
            }
            if n < parts.len() {
                return array_from_iter(n, parts[..n].iter().map(|&p| mk(p)));
            }
        }
        let count = hay.iter().filter(|&&c| c == sep).count() + 1;
        return array_from_iter(count, hay.split(|&c| c == sep).map(mk));
    }
    let mut strs = Vec::new();
    for_each_part(hay, sp, |part| {
        strs.push(mk(part));
        true
    });
    array(&strs)
}

unsafe fn split_masked<T: Copy + PartialEq>(hay: &[T], sp: &[T], limit: usize, mask: u64, mut mk: impl FnMut(&[T]) -> u64) -> u64 {
    if limit == 0 { return array(&[]); }
    let elem = |idx: usize, s: &[T], mk: &mut dyn FnMut(&[T]) -> u64| {
        if idx < 64 && ((mask >> idx) & 1) != 0 { mk(s) } else { imm(0) }
    };
    if limit <= 16 {
        let mut buf = [0u64; 16];
        let mut n = 0usize;
        for_each_part(hay, sp, |part| {
            buf[n] = elem(n, part, &mut mk);
            n += 1;
            n < limit
        });
        return array(&buf[..n]);
    }
    let mut out = Vec::with_capacity(limit.min(64));
    for_each_part(hay, sp, |part| {
        let v = elem(out.len(), part, &mut mk);
        out.push(v);
        out.len() < limit
    });
    array(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_split(sep: u64, s: u64) -> u64 {
    dispatch_split(sep, s, |hay, sp| split_slice(hay, sp, |b| from_bytes(b)), |hay, sp| split_slice(hay, sp, |u| from_units(u)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_split_mask(sep: u64, s: u64, limit: u64, mask: u64) -> u64 {
    let lim = (limit as i64 >> 1).max(0) as usize;
    let m = (mask as i64 >> 1) as u64;
    dispatch_split(sep, s, |hay, sp| split_masked(hay, sp, lim, m, |b| from_bytes(b)), |hay, sp| split_masked(hay, sp, lim, m, |u| from_units(u)))
}

unsafe fn dispatch_split(
    sep: u64,
    s: u64,
    narrow: impl FnOnce(&[u8], &[u8]) -> u64,
    wide: impl FnOnce(&[u16], &[u16]) -> u64,
) -> u64 {
    fn to_u16<'a>(u: Units<'a>) -> Cow<'a, [u16]> {
        match u { Units::Wide(w) => Cow::Borrowed(w), other => Cow::Owned(other.to_vec()) }
    }
    match (units(s), units(sep)) {
        (Units::Narrow(hay), Units::Narrow(sp)) => narrow(hay, sp),
        (Units::Wide(hay), Units::Wide(sp)) => wide(hay, sp),
        (us, usep) => wide(&to_u16(us), &to_u16(usep)),
    }
}

/// Lowercase or uppercase by Unicode full case mapping, as JavaScript does. Lone surrogates stay as they are.
unsafe fn map_case(s: u64, upper: bool) -> u64 {
    if let Units::Narrow(b) = units(s) {
        if b.is_ascii() { return from_bytes(&if upper { b.to_ascii_uppercase() } else { b.to_ascii_lowercase() }) }
    }
    let u = units(s).to_vec();
    let (mut out, mut run) = (vec![], String::new());
    let flush = |run: &mut String, out: &mut Vec<u16>| {
        let m = if upper { run.to_uppercase() } else { run.to_lowercase() };
        out.extend(m.encode_utf16());
        run.clear();
    };
    for r in char::decode_utf16(u.iter().copied()) {
        match r {
            Ok(c) => run.push(c),
            Err(e) => {
                flush(&mut run, &mut out);
                out.push(e.unpaired_surrogate());
            }
        }
    }
    flush(&mut run, &mut out);
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_to_lower(s: u64) -> u64 { map_case(s, false) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_to_upper(s: u64) -> u64 { map_case(s, true) }

/// White space and line terminators as `String.prototype.trim` removes them.
fn js_space(c: u16) -> bool {
    matches!(c, 9..=13 | 32 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_trim(s: u64) -> u64 {
    let u = units(s);
    let a = (0..u.len()).find(|&i| !js_space(u.at(i))).unwrap_or(u.len());
    let b = (a..u.len()).rev().find(|&i| !js_space(u.at(i))).map_or(a, |i| i + 1);
    sub(s, a, b)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_str_join_with(sep: u64, xs: u64) -> u64 {
    let sep = units(sep).to_vec();
    let mut out = vec![];
    for (i, &x) in crate::array::elems(xs).iter().enumerate() {
        if i > 0 { out.extend(&sep) }
        out.extend(units(x).iter());
    }
    from_units(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn split_vec(sep: u64, s: u64) -> Vec<String> {
        let a = rt_str_split(sep, s);
        let out: Vec<String> = crate::array::elems(a).iter().map(|&x| text(x)).collect();
        dec(a);
        out
    }

    #[test]
    fn str_split_edge_cases_and_no_leaks() {
        let _g = crate::TEST_LOCK.lock().unwrap();
        unsafe {
            let base = crate::STATS[1] as i64 - crate::STATS[2] as i64;
            let empty = new_str(&[b""]);
            let space = new_str(&[b" "]);
            let colons = new_str(&[b"::"]);
            let s1 = new_str(&[b"a b  c"]);
            let s2 = new_str(&[b"a::b::"]);
            let wide_s = new_str(&["α,β".as_bytes()]);
            let comma = new_str(&[b","]);
            let emoji_s = new_str(&["a😀b".as_bytes()]);
            let emoji_sep = new_str(&["😀".as_bytes()]);
            let multi = new_str(&[b"hel", b"lo ", b"world"]);
            assert_eq!(text(multi), "hello world");

            assert_eq!(split_vec(empty, empty), Vec::<String>::new());
            assert_eq!(split_vec(space, empty), vec![""]);
            assert_eq!(split_vec(empty, colons), vec![":", ":"]);
            assert_eq!(split_vec(space, s1), vec!["a", "b", "", "c"]);
            assert_eq!(split_vec(colons, s2), vec!["a", "b", ""]);
            assert_eq!(split_vec(comma, wide_s), vec!["α", "β"]);
            assert_eq!(split_vec(emoji_sep, emoji_s), vec!["a", "b"]);

            let a = new_str(&[b"foo"]);
            let sp = new_str(&[b" "]);
            let c = new_str(&[b"bar"]);
            let joined = rt_str_append3(a, sp, c);
            assert_eq!(text(joined), "foo bar");
            dec(joined);
            dec(sp);
            dec(c);

            let line = new_str(&[b"2026 /api/users 200 1"]);
            let sp2 = new_str(&[b" "]);
            let masked = rt_str_split_mask(sp2, line, imm(3), imm(0b110));
            let elems = crate::array::elems(masked);
            assert_eq!(elems.len(), 3);
            assert_eq!(elems[0], imm(0));
            assert_eq!(text(elems[1]), "/api/users");
            assert_eq!(text(elems[2]), "200");
            dec(masked);
            dec(line);
            dec(sp2);

            for s in [empty, space, colons, s1, s2, wide_s, comma, emoji_s, emoji_sep, multi] {
                dec(s);
            }
            let after = crate::STATS[1] as i64 - crate::STATS[2] as i64;
            assert_eq!(after - base, 0, "leaked {} cell(s)", after - base);
        }
    }
}
