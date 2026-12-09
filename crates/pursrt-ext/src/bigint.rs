//! `JS.BigInt` (js-bigints). A BigInt is a BUF cell holding its two's-complement bytes, little-endian, so it is freed with
//! the buffers and the reference counter never walks it. Operations follow JavaScript's: `/` and `%` truncate, `mod` and
//! `div` are the Euclidean pair the package defines, and a negative shift count shifts the other way.
use super::*;
use crate::buffer::{data, int_of, new_buf, num_of};
use num_bigint::BigInt;

unsafe fn big(v: u64) -> BigInt { BigInt::from_signed_bytes_le(data(v)) }

unsafe fn cell(n: &BigInt) -> u64 {
    let b = n.to_signed_bytes_le();
    new_buf(&[&b[..]])
}

unsafe fn bool_of(b: bool) -> u64 { if b { TRUE } else { FALSE } }

fn zero() -> BigInt { BigInt::from(0) }

/// The count an exponent or shift is given as, which must fit in a `usize`.
fn count(n: &BigInt) -> usize { n.to_str_radix(10).parse().unwrap_or_else(|_| throw("Maximum BigInt size exceeded")) }

fn parse_digits(d: &str, radix: u32) -> Option<BigInt> {
    if !(2..=36).contains(&radix) || d.is_empty() || !d.chars().all(|c| c.is_digit(radix)) { return None }
    BigInt::parse_bytes(d.as_bytes(), radix)
}

/// `BigInt(s)`: whitespace around the literal is ignored, an empty string is 0, and only decimal takes a sign.
fn parse_js(s: &str) -> Option<BigInt> {
    let s = s.trim();
    if s.is_empty() { return Some(zero()) }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(d) = s.strip_prefix(prefix) { return parse_digits(d, radix) }
    }
    match s.strip_prefix('-') {
        Some(d) => parse_digits(d, 10).map(|n| -n),
        None => parse_digits(s.strip_prefix('+').unwrap_or(s), 10),
    }
}

/// `x mod y`: the remainder of `x` by `|y|`, in `[0, |y|)`, and 0 when `y` is 0.
fn modulo(x: &BigInt, y: &BigInt) -> BigInt {
    if *y == zero() { return zero() }
    let m = if *y < zero() { -y.clone() } else { y.clone() };
    ((x % &m) + &m) % &m
}

fn divide(x: &BigInt, y: &BigInt) -> BigInt {
    if *y == zero() { return zero() }
    (x - modulo(x, y)) / y
}

/// `x << n`, or `x >> n` when `right`: a negative count shifts the other way.
unsafe fn shift(x: u64, n: u64, right: bool) -> u64 {
    let (x, n) = (big(x), big(n));
    let up = (n >= zero()) != right;
    let k = count(&if n < zero() { -n } else { n });
    cell(&if up { x << k } else { x >> k })
}

/// `asIntN` (signed) or `asUintN`: `x` wrapped to `bits` bits.
unsafe fn wrap(bits: u64, x: u64, signed: bool) -> u64 {
    let bits = int_of(bits);
    if bits <= 0 { return cell(&zero()) }
    let bits = bits as usize;
    let modulus = BigInt::from(1) << bits;
    let r = modulo(&big(x), &modulus);
    let half = BigInt::from(1) << (bits - 1);
    cell(&if signed && r >= half { r - modulus } else { r })
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_from_string(just: u64, nothing: u64, s: u64) -> u64 {
    let n = parse_js(&text(s)).map(|n| cell(&n));
    maybe_val(just, nothing, n.map(Own))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_from_string_as(just: u64, nothing: u64, radix: u64, s: u64) -> u64 {
    let s = text(s);
    let (neg, d) = match s.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, s.as_str()),
    };
    let n = parse_digits(d, int_of(radix) as u32).map(|n| cell(&if neg { -n } else { n }));
    maybe_val(just, nothing, n.map(Own))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_from_int(n: u64) -> u64 { cell(&BigInt::from(int_of(n))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_from_number(just: u64, nothing: u64, x: u64) -> u64 {
    let x = num_of(x);
    let n = (x.is_finite() && x.fract() == 0.0).then(|| cell(&BigInt::parse_bytes(format!("{x:.0}").as_bytes(), 10).unwrap()));
    maybe_val(just, nothing, n.map(Own))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_from_type_level_int(s: u64) -> u64 {
    let t = text(s);
    cell(&parse_js(&t).unwrap_or_else(|| throw(&format!("Cannot convert {t} to a BigInt"))))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_to_number(x: u64) -> u64 { boxed_num(big(x).to_str_radix(10).parse::<f64>().unwrap()) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_add(x: u64, y: u64) -> u64 { cell(&(big(x) + big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_sub(x: u64, y: u64) -> u64 { cell(&(big(x) - big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_mul(x: u64, y: u64) -> u64 { cell(&(big(x) * big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_zero() -> u64 { cell(&zero()) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_one() -> u64 { cell(&BigInt::from(1)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_mod(x: u64, y: u64) -> u64 { cell(&modulo(&big(x), &big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_div(x: u64, y: u64) -> u64 { cell(&divide(&big(x), &big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_degree(x: u64) -> u64 {
    let x = big(x);
    cell(&if x < zero() { -x } else { x })
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_pow(x: u64, y: u64) -> u64 {
    let (x, y) = (big(x), big(y));
    if y < zero() { return cell(&zero()) }
    let e = u32::try_from(count(&y)).unwrap_or_else(|_| throw("Maximum BigInt size exceeded"));
    cell(&x.pow(e))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_or(x: u64, y: u64) -> u64 { cell(&(big(x) | big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_and(x: u64, y: u64) -> u64 { cell(&(big(x) & big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_xor(x: u64, y: u64) -> u64 { cell(&(big(x) ^ big(y))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_not(x: u64) -> u64 { cell(&!big(x)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_shl(x: u64, n: u64) -> u64 { shift(x, n, false) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_shr(x: u64, n: u64) -> u64 { shift(x, n, true) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_equals(x: u64, y: u64) -> u64 { bool_of(big(x) == big(y)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_compare(x: u64, y: u64) -> u64 { imm(big(x).cmp(&big(y)) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_show(x: u64) -> u64 { new_str(&[big(x).to_str_radix(10).as_bytes()]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_show_as(radix: u64, x: u64) -> u64 {
    let r = int_of(radix);
    if !(2..=36).contains(&r) { throw("toString() radix must be between 2 and 36") }
    new_str(&[big(x).to_str_radix(r as u32).as_bytes()])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_as_int_n(bits: u64, x: u64) -> u64 { wrap(bits, x, true) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bi_as_uint_n(bits: u64, x: u64) -> u64 { wrap(bits, x, false) }
