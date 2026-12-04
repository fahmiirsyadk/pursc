//! Numbers: boxed f64 cells `[rc | NUM | 1][f64 bits]`, and the Number instances, Math and Int conversions of the
//! Prelude and `Data.Int`. Each function does what the JavaScript it replaces does, so `show` matches Node.
use super::*;
use crate::effect::{cap, effect};
use crate::string::{new_str, text, utf8};

const JUST: u64 = 1;
pub(crate) const NOTHING: u64 = 1;

pub(crate) unsafe fn num(v: u64) -> f64 { f64::from_bits(*(v as *const u64).add(1)) }

pub(crate) unsafe fn boxed(x: f64) -> u64 {
    let p = rt_alloc(NUM, 1);
    *p.add(1) = x.to_bits();
    p as u64
}

fn int(w: u64) -> i64 { (w as i64) >> 1 }

const fn word(n: i64) -> u64 { ((n << 1) | 1) as u64 }

fn boolean(b: bool) -> u64 { if b { TRUE } else { FALSE } }

pub(crate) unsafe fn just(x: u64) -> u64 {
    let p = rt_alloc(JUST, 1);
    *p.add(1) = x;
    p as u64
}

/// `ToInt32`, which JavaScript's `| 0` applies to a Number.
fn to_int32(x: f64) -> i64 {
    if x.is_finite() { (x.trunc().rem_euclid(4294967296.0) as u32) as i32 as i64 } else { 0 }
}

/// `Number.prototype.toString` for a Number: the shortest digits that round-trip, in JavaScript's layout.
pub fn js_number(x: f64) -> String {
    if x.is_nan() { return "NaN".into() }
    if x.is_infinite() { return if x > 0.0 { "Infinity" } else { "-Infinity" }.into() }
    if x == 0.0 { return "0".into() }
    let e = format!("{:e}", x.abs());
    let (m, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let digits: String = m.chars().filter(|c| *c != '.').collect();
    let (k, n) = (digits.len() as i32, exp.parse::<i32>().unwrap_or(0) + 1);
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let mant = if k == 1 { digits.clone() } else { format!("{}.{}", &digits[..1], &digits[1..]) };
        format!("{mant}e{}{}", if n - 1 < 0 { '-' } else { '+' }, (n - 1).abs())
    };
    if x < 0.0 { format!("-{body}") } else { body }
}

/// `showNumberImpl`: the JavaScript string, with `.0` after a plain integer.
pub fn show_number(x: f64) -> String {
    let s = js_number(x);
    if s.bytes().all(|c| c.is_ascii_digit() || c == b'-') { s + ".0" } else { s }
}

/// `parseFloat`: the longest numeric prefix after leading whitespace, or NaN.
fn js_parse_float(s: &str) -> f64 {
    let t = s.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let (sign, t) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    if t.starts_with("Infinity") { return sign * f64::INFINITY }
    let b = t.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() { i += 1 }
        i
    };
    let ie = digits(0);
    let (ip, mut i) = (&t[..ie], ie);
    let mut fp = "";
    if b.get(i) == Some(&b'.') {
        let j = digits(i + 1);
        fp = &t[i + 1..j];
        i = j;
    }
    if ip.is_empty() && fp.is_empty() { return f64::NAN }
    let mut exp = "";
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let j = if matches!(b.get(i + 1), Some(b'+' | b'-')) { i + 2 } else { i + 1 };
        let k = digits(j);
        if k > j { exp = &t[i..k] }
    }
    let n = format!("{}.{}{exp}", if ip.is_empty() { "0" } else { ip }, if fp.is_empty() { "0" } else { fp });
    sign * n.parse::<f64>().unwrap_or(f64::NAN)
}

/// Math.round: halves go up, so -2.5 is -2, and a negative input that rounds to zero is -0.
fn js_round(x: f64) -> f64 {
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    if r == 0.0 && x.is_sign_negative() { -0.0 } else { r }
}

/// Math.sign keeps NaN and the sign of zero.
fn js_sign(x: f64) -> f64 { if x == 0.0 || x.is_nan() { x } else { x.signum() } }

/// Math.pow: a NaN exponent gives NaN, a zero exponent gives 1, and 1 or -1 to an infinite power gives NaN.
fn js_pow(x: f64, y: f64) -> f64 {
    if y.is_nan() { f64::NAN } else if y == 0.0 { 1.0 } else if x.abs() == 1.0 && y.is_infinite() { f64::NAN } else { x.powf(y) }
}

/// Math.max and Math.min: NaN wins, and +0 is larger than -0.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a == b { if a.is_sign_negative() { b } else { a } } else if a > b { a } else { b }
}

fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a == b { if a.is_sign_negative() { a } else { b } } else if a < b { a } else { b }
}

/// `Int.toString(radix)`, lowercase digits with a minus sign.
fn radix_string(n: i64, radix: u32) -> String {
    let r = radix as u64;
    let mut u = n.unsigned_abs();
    let mut d = String::new();
    loop {
        d.push(char::from_digit((u % r) as u32, radix).unwrap_or('0'));
        u /= r;
        if u == 0 { break }
    }
    if n < 0 { d.push('-') }
    d.chars().rev().collect()
}

/// `fromStringAsImpl`'s regex and `parseInt`: an optional sign and digits of the radix, nothing else, and a
/// result that fits in 32 bits.
fn parse_radix(s: &str, radix: i64) -> Option<i64> {
    let radix = u32::try_from(radix).ok().filter(|r| (2..=36).contains(r))?;
    let (neg, d) = match s.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if d.is_empty() || !d.chars().all(|c| c.is_digit(radix)) { return None }
    let v = i64::from_str_radix(d, radix).ok()?;
    i32::try_from(if neg { -v } else { v }).ok().map(i64::from)
}

macro_rules! unary {
    ($($name:ident: $f:expr),* $(,)?) => { $( #[no_mangle] pub unsafe extern "C-unwind" fn $name(x: u64) -> u64 { boxed(($f)(num(x))) } )* };
}

macro_rules! binary {
    ($($name:ident: $f:expr),* $(,)?) => { $( #[no_mangle] pub unsafe extern "C-unwind" fn $name(a: u64, b: u64) -> u64 { boxed(($f)(num(a), num(b))) } )* };
}

unary! {
    rt_num_abs: f64::abs, rt_num_acos: f64::acos, rt_num_asin: f64::asin, rt_num_atan: f64::atan, rt_num_ceil: f64::ceil,
    rt_num_cos: f64::cos, rt_num_exp: f64::exp, rt_num_floor: f64::floor, rt_num_log: f64::ln, rt_num_round: js_round,
    rt_num_sign: js_sign, rt_num_sin: f64::sin, rt_num_sqrt: f64::sqrt, rt_num_tan: f64::tan, rt_num_trunc: f64::trunc,
}

binary! {
    rt_num_add: |a, b| a + b, rt_num_sub: |a, b| a - b, rt_num_mul: |a, b| a * b, rt_num_div: |a, b| a / b,
    rt_num_atan2: f64::atan2, rt_num_max: js_max, rt_num_min: js_min, rt_num_pow: js_pow, rt_num_remainder: |a, b| a % b,
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_eq(a: u64, b: u64) -> u64 { boolean(num(a) == num(b)) }

/// `ordNumberImpl`: the orderings are the first three arguments, and the result is one of them.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_ord(lt: u64, eq: u64, gt: u64, a: u64, b: u64) -> u64 {
    let (x, y) = (num(a), num(b));
    if x < y { lt } else if x == y { eq } else { gt }
}

/** The Number ordering operators, which are JavaScript's comparisons: every comparison with NaN is false, where `compare`
has to answer GT. */
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_lt(a: u64, b: u64) -> u64 { boolean(num(a) < num(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_gt(a: u64, b: u64) -> u64 { boolean(num(a) > num(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_le(a: u64, b: u64) -> u64 { boolean(num(a) <= num(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_ge(a: u64, b: u64) -> u64 { boolean(num(a) >= num(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_is_nan(x: u64) -> u64 { boolean(num(x).is_nan()) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_is_finite(x: u64) -> u64 { boolean(num(x).is_finite()) }

/// `fromStringImpl(str, isFinite, just, nothing)`: a finite parse is `Just`, and the callbacks are not needed.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_from_string(s: u64, _: u64, _: u64, _: u64) -> u64 {
    let x = js_parse_float(std::str::from_utf8(&utf8(s)).unwrap_or(""));
    if x.is_finite() { just(boxed(x)) } else { NOTHING }
}

/// 64 random bits from a hasher seeded by the operating system, so each call differs.
pub(crate) fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

/// `Math.random` in [0, 1): the top 53 random bits.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_random(_: u64) -> u64 { boxed((random_u64() >> 11) as f64 / (1u64 << 53) as f64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_show_num(x: u64) -> u64 { new_str(&[show_number(num(x)).as_bytes()]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_to_num(n: u64) -> u64 { boxed(int(n) as f64) }

/// `fromNumberImpl(just, nothing, n)`: `Just` when `n` is an integer in 32-bit range (`(n | 0) === n`).
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_from_num(_: u64, _: u64, n: u64) -> u64 {
    let x = num(n);
    if x.fract() == 0.0 && (i32::MIN as f64..=i32::MAX as f64).contains(&x) { just(word(x as i64)) } else { NOTHING }
}

/// `intDegree`: the magnitude of an Int, capped at the largest Int.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_degree(x: u64) -> u64 { word((x as i64 >> 1).abs().min(i32::MAX as i64)) }

/// Quickcheck's `float32ToInt32`: the bits of `n` rounded to a 32-bit float, read as a signed Int.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_float32_to_int32(n: u64) -> u64 { word((num(n) as f32).to_bits() as i32 as i64) }

/// `fromStringAsImpl(just, nothing, radix, s)`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_from_string(_: u64, _: u64, radix: u64, s: u64) -> u64 {
    match parse_radix(std::str::from_utf8(&utf8(s)).unwrap_or(""), int(radix)) {
        Some(n) => just(word(n)),
        None => NOTHING,
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_to_string_as(radix: u64, n: u64) -> u64 { new_str(&[radix_string(int(n), int(radix) as u32).as_bytes()]) }

/// Integer division and remainder, and `pow`, are the JavaScript float operation followed by `| 0`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_quot(a: u64, b: u64) -> u64 { word(to_int32(int(a) as f64 / int(b) as f64)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_rem(a: u64, b: u64) -> u64 { word(to_int32(int(a) as f64 % int(b) as f64)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_int_pow(a: u64, b: u64) -> u64 { word(to_int32(js_pow(int(a) as f64, int(b) as f64))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_and(a: u64, b: u64) -> u64 { word(int(a) & int(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_or(a: u64, b: u64) -> u64 { word(int(a) | int(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_xor(a: u64, b: u64) -> u64 { word(int(a) ^ int(b)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_shl(a: u64, b: u64) -> u64 { word((int(a) as i32).wrapping_shl(int(b) as u32) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_shr(a: u64, b: u64) -> u64 { word((int(a) as i32).wrapping_shr(int(b) as u32) as i64) }

/// `>>>` yields an unsigned 32-bit value, which is kept unwrapped as a Number would be.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_zshr(a: u64, b: u64) -> u64 { word((int(a) as i32 as u32).wrapping_shr(int(b) as u32) as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_bits_complement(a: u64) -> u64 { word(!int(a)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_show_int(n: i64) -> u64 { new_str(&[(n >> 1).to_string().as_bytes()]) }

const SHOW_CASES: [(f64, &str); 18] = [
    (0.0, "0.0"), (1.0, "1.0"), (-1.0, "-1.0"), (500.0, "500.0"),
    (1e10, "10000000000.0"), (1e10 + 0.5, "10000000000.5"), (-1e10, "-10000000000.0"), (-1e10 - 0.5, "-10000000000.5"),
    (1e21, "1e+21"), (1e-21, "1e-21"), (1.5e21, "1.5e+21"), (1.5e-10, "1.5e-10"),
    (f64::NAN, "NaN"), (f64::INFINITY, "Infinity"), (f64::NEG_INFINITY, "-Infinity"), (0.1, "0.1"), (-2.5, "-2.5"), (123456.789, "123456.789"),
];

/// Runs `testNumberShow`'s cases through the Show closure it is given; a mismatch is an uncaught error, as in Node.
extern "C-unwind" fn show_cases(f: u64, _: u64) -> u64 {
    unsafe {
        let show = cap(f, 0);
        for (x, want) in SHOW_CASES {
            inc(show);
            let got = rt_apply(show, boxed(x));
            if &utf8(got)[..] != want.as_bytes() {
                eprintln!("For {x}, expected {want}, got: {}.", text(got));
                std::process::exit(1)
            }
            dec(got);
        }
        UNIT
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_test_number_show(show: u64) -> u64 { effect(show_cases, &[show]) }

/// The exact decimal digits of a finite |x| and the exponent of the first one (`0` is `[0]`, `0`).
fn exact(x: f64) -> (Vec<u8>, i32) {
    let s = format!("{:.800e}", x.abs());
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let mut d: Vec<u8> = m.bytes().filter(u8::is_ascii_digit).map(|c| c - b'0').collect();
    while d.len() > 1 && d.last() == Some(&0) { d.pop(); }
    (d, e.parse().unwrap_or(0))
}

/// Adds one to a digit string; true when it overflowed to all zeros.
fn incr(m: &mut [u8]) -> bool {
    for c in m.iter_mut().rev() {
        if *c == 9 { *c = 0 } else { *c += 1; return false }
    }
    true
}

fn digits_str(m: &[u8]) -> String { m.iter().map(|c| (c + b'0') as char).collect() }

/// `p` significant digits of |x|, rounded half up as JavaScript does, and the exponent of the first.
fn sig(x: f64, p: usize) -> (Vec<u8>, i32) {
    let (d, e) = exact(x);
    if d.len() <= p {
        let mut m = d;
        m.resize(p, 0);
        return (m, e);
    }
    let mut m = d[..p].to_vec();
    if d[p] >= 5 && incr(&mut m) {
        m.insert(0, 1);
        m.pop();
        return (m, e + 1);
    }
    (m, e)
}

fn exp_form(m: &[u8], e: i32) -> String {
    let s = digits_str(m);
    let mant = if s.len() > 1 { format!("{}.{}", &s[..1], &s[1..]) } else { s };
    format!("{mant}e{}{}", if e < 0 { '-' } else { '+' }, e.abs())
}

/// `toFixed`: the integer nearest to |x| * 10^f, rounded half up, with f decimals.
fn to_fixed(x: f64, f: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 { return js_number(x) }
    let (d, e) = exact(x);
    let keep = e + 1 + f as i32;
    let mut m: Vec<u8> = match keep {
        k if k < 0 => vec![],
        0 => vec![],
        k => {
            let mut m = d[..(k as usize).min(d.len())].to_vec();
            m.resize(k as usize, 0);
            m
        }
    };
    if keep == 0 && d[0] >= 5 { m = vec![1] }
    if keep > 0 && (keep as usize) < d.len() && d[keep as usize] >= 5 && incr(&mut m) { m.insert(0, 1) }
    let mut s = digits_str(&m);
    while s.len() < f + 1 { s.insert(0, '0') }
    if f > 0 { s.insert(s.len() - f, '.') }
    if x < 0.0 { format!("-{s}") } else { s }
}

fn to_precision(x: f64, p: usize) -> String {
    if !x.is_finite() { return js_number(x) }
    let (m, e) = sig(x, p);
    let s = digits_str(&m);
    let body = if e < -6 || e >= p as i32 {
        exp_form(&m, e)
    } else if e >= 0 {
        let k = e as usize + 1;
        if k < p { format!("{}.{}", &s[..k], &s[k..]) } else { s }
    } else {
        format!("0.{}{s}", "0".repeat((-e - 1) as usize))
    };
    if x < 0.0 { format!("-{body}") } else { body }
}

fn to_exponential(x: f64, f: usize) -> String {
    if !x.is_finite() { return js_number(x) }
    let (m, e) = sig(x, f + 1);
    let body = exp_form(&m, e);
    if x < 0.0 { format!("-{body}") } else { body }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_to_precision(p: u64, x: u64) -> u64 { new_str(&[to_precision(num(x), int(p) as usize).as_bytes()]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_to_fixed(f: u64, x: u64) -> u64 { new_str(&[to_fixed(num(x), int(f) as usize).as_bytes()]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_to_exponential(f: u64, x: u64) -> u64 { new_str(&[to_exponential(num(x), int(f) as usize).as_bytes()]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_num_to_string(x: u64) -> u64 { new_str(&[js_number(num(x)).as_bytes()]) }

