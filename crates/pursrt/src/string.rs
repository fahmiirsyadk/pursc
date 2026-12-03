//! Strings: `[header][byte length][capacity][UTF-8 bytes]` cells, compared, appended and shown.
use super::*;

/// Strings are `[header][byte length][capacity][UTF-8 bytes, zero padded]`. Comparisons and shows borrow
/// their arguments; `rt_str_append` consumes its left one.
pub(crate) unsafe fn bytes<'a>(s: u64) -> &'a [u8] {
    let p = s as *const u64;
    std::slice::from_raw_parts(p.add(3) as *const u8, *p.add(1) as usize)
}

pub(crate) unsafe fn new_str(parts: &[&[u8]]) -> u64 {
    let len: usize = parts.iter().map(|b| b.len()).sum();
    let p = str_cells(len);
    *p.add(1) = len as u64;
    let mut d = p.add(3) as *mut u8;
    for b in parts {
        std::ptr::copy_nonoverlapping(b.as_ptr(), d, b.len());
        d = d.add(b.len());
    }
    p as u64
}

unsafe fn str_cells(cap: usize) -> *mut u64 {
    let p = rt_alloc(STR, 2 + cap.div_ceil(8) as u64);
    *p.add(2) = cap as u64;
    p
}

/// `a <> b`. A unique left string with room is extended in place; otherwise the result gets double the
/// room when `a` is unique, so repeated appends to one string are amortized linear.
#[no_mangle]
pub unsafe extern "C" fn rt_str_append(a: u64, b: u64) -> u64 {
    let (la, lb) = (bytes(a).len(), bytes(b).len());
    let n = la + lb;
    let p = a as *mut u64;
    let unique = *(p as *mut u32) == 1;
    if unique && a != b && *p.add(2) as usize >= n {
        std::ptr::copy_nonoverlapping(bytes(b).as_ptr(), (p.add(3) as *mut u8).add(la), lb);
        *p.add(1) = n as u64;
        return a;
    }
    let q = str_cells(if unique { 2 * n } else { n });
    *q.add(1) = n as u64;
    let d = q.add(3) as *mut u8;
    std::ptr::copy_nonoverlapping(bytes(a).as_ptr(), d, la);
    std::ptr::copy_nonoverlapping(bytes(b).as_ptr(), d.add(la), lb);
    dec(a);
    q as u64
}

/// Boolean immediate.
#[no_mangle]
pub unsafe extern "C" fn rt_str_eq(a: u64, b: u64) -> u64 { if bytes(a) == bytes(b) { 3 } else { 1 } }

/// -1, 0 or 1 by UTF-8 byte order, which is code point order.
#[no_mangle]
pub unsafe extern "C" fn rt_str_cmp(a: u64, b: u64) -> i64 { bytes(a).cmp(bytes(b)) as i64 }

/// Escapes as Prelude's `showStringImpl`: named escapes, other control characters in decimal,
/// followed by `\&` when a digit comes next.
#[no_mangle]
pub unsafe extern "C" fn rt_show_str(s: u64) -> u64 {
    let b = bytes(s);
    let mut out = vec![b'"'];
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'"' | b'\\' => out.extend([b'\\', c]),
            7 => out.extend(b"\\a"),
            8 => out.extend(b"\\b"),
            12 => out.extend(b"\\f"),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            11 => out.extend(b"\\v"),
            0..=31 | 127 => {
                out.push(b'\\');
                out.extend(c.to_string().as_bytes());
                if b.get(i + 1).is_some_and(u8::is_ascii_digit) { out.extend(b"\\&") }
            }
            _ => out.push(c),
        }
    }
    out.push(b'"');
    new_str(&[&out])
}
