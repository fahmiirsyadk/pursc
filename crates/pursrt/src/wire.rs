//! `Pursc.HTTP.Wire`'s scalars: each is written straight onto the text so far, extended in place when that text is
//! unique, and read back into the codec's `Got` without an intermediate `Maybe`, slice or `show`. An `Int` is its
//! digits and a comma, a `Number` JavaScript's text of it and a comma, and a `String` its length in units,
//! a colon and its units. Lengths and offsets count UTF-16 units, as Node's strings do.
use super::*;
use crate::number::{boxed, js_number, num};
use crate::string::{append_slices, new_str, units, Units};

/// `acc` (owned) with `piece` after it.
unsafe fn append_ascii(acc: u64, piece: &[u8]) -> u64 { append_slices(acc, &[], &[Units::Narrow(piece)]) }

/// `got v j`, with `got` borrowed and `v` owned.
unsafe fn got(got: u64, v: u64, j: usize) -> u64 {
    inc(got);
    rt_apply(rt_apply(got, v), imm(j as i64))
}

/// `bad msg`, with `bad` borrowed.
unsafe fn bad(bad: u64, msg: &str) -> u64 {
    inc(bad);
    rt_apply(bad, new_str(&[msg.as_bytes()]))
}

/// The ASCII text from unit `i` up to the next `end`, and the offset after `end`. A unit past ASCII ends nothing and
/// fails the token, since no scalar's text has one.
unsafe fn token(s: &Units, i: i64, end: u8) -> Option<(Vec<u8>, usize)> {
    if i < 0 { return None }
    let mut t = Vec::with_capacity(24);
    for k in i as usize..s.len() {
        let c = s.at(k);
        if c == end as u16 { return Some((t, k + 1)) }
        if c >= 0x80 { return None }
        t.push(c as u8);
    }
    None
}

/// Decimal digits with an optional minus sign that fit an `Int`.
fn parse_int(t: &[u8]) -> Option<i64> {
    let digits = t.strip_prefix(b"-").unwrap_or(t);
    if digits.is_empty() || digits.len() > 10 || !digits.iter().all(u8::is_ascii_digit) { return None }
    let n = std::str::from_utf8(t).ok()?.parse::<i64>().ok()?;
    (i32::MIN as i64..=i32::MAX as i64).contains(&n).then_some(n)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_wire_put_int(n: u64, acc: u64) -> u64 {
    let mut b = [0u8; 12];
    let mut w = std::io::Cursor::new(&mut b[..]);
    let _ = std::io::Write::write_fmt(&mut w, format_args!("{},", (n as i64) >> 1));
    let k = w.position() as usize;
    append_ascii(acc, &b[..k])
}

/// JavaScript's text of the number, as Node's side writes it, so both write the same text.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_wire_put_number(x: u64, acc: u64) -> u64 {
    let x = num(x);
    let t = if x == 0.0 && x.is_sign_negative() { "-0".into() } else { js_number(x) };
    append_slices(acc, &[], &[Units::Narrow(t.as_bytes()), Units::Narrow(b",")])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_wire_put_string(t: u64, acc: u64) -> u64 {
    let u = units(t);
    let mut b = [0u8; 21];
    let mut w = std::io::Cursor::new(&mut b[..]);
    let _ = std::io::Write::write_fmt(&mut w, format_args!("{}:", u.len()));
    let k = w.position() as usize;
    append_slices(acc, &[t], &[Units::Narrow(&b[..k]), u])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_wire_get_int(g: u64, b: u64, s: u64, i: u64) -> u64 {
    match token(&units(s), (i as i64) >> 1, b',') {
        Some((t, j)) => match parse_int(&t) {
            Some(n) => got(g, imm(n), j),
            None => bad(b, "expected an integer"),
        },
        None => bad(b, "expected an integer"),
    }
}

/// What `rt_wire_put_number` writes: an optional minus, digits with an optional fraction and exponent, `Infinity`
/// or `NaN`. Node's side accepts the same.
fn number_text(t: &[u8]) -> bool {
    let t = t.strip_prefix(b"-").unwrap_or(t);
    if t == b"Infinity" || t == b"NaN" { return true }
    let (m, e) = match t.iter().position(|&c| c == b'e') { Some(k) => (&t[..k], Some(&t[k + 1..])), None => (t, None) };
    let (int, frac) = match m.iter().position(|&c| c == b'.') { Some(k) => (&m[..k], Some(&m[k + 1..])), None => (m, None) };
    let digits = |d: &[u8]| !d.is_empty() && d.iter().all(u8::is_ascii_digit);
    digits(int) && frac.is_none_or(digits) && e.is_none_or(|e| matches!(e.first(), Some(b'+' | b'-')) && digits(&e[1..]))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_wire_get_number(g: u64, b: u64, s: u64, i: u64) -> u64 {
    let parsed = token(&units(s), (i as i64) >> 1, b',').filter(|(t, _)| number_text(t) && t != b"-NaN").and_then(|(t, j)| {
        let x = match &t[..] { b"Infinity" => f64::INFINITY, b"-Infinity" => f64::NEG_INFINITY, b"NaN" => f64::NAN, _ => std::str::from_utf8(&t).ok()?.parse::<f64>().ok()? };
        Some((x, j))
    });
    match parsed {
        Some((x, j)) => got(g, boxed(x), j),
        None => bad(b, "expected a number"),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_wire_get_string(g: u64, b: u64, s: u64, i: u64) -> u64 {
    let u = units(s);
    let span = token(&u, (i as i64) >> 1, b':').and_then(|(t, j)| {
        if t.is_empty() || t.len() > 10 || !t.iter().all(u8::is_ascii_digit) { return None }
        let n = std::str::from_utf8(&t).ok()?.parse::<usize>().ok()?;
        (j + n <= u.len()).then_some((j, j + n))
    });
    match span {
        Some((from, to)) => got(g, crate::string::sub(s, from, to), to),
        None => bad(b, "expected a string"),
    }
}
