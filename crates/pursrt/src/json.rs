//! `Data.Argonaut.Core` and `Data.Argonaut.Parser` (`argonaut-core`), using native PureScript representations:
//! `nullable::NULLISH` (null), `Boolean` (`TRUE`/`FALSE`), `Number` (`NUM`), `String` (`STR`/`WSTR`),
//! `Array` (`ARR`), and `Foreign.Object` (`OBJ`).
use super::*;
use crate::array::elems;
use crate::nullable::NULLISH;
use crate::number::{boxed, js_number, num};
use crate::object::{new_obj, obj_pairs};
use crate::string::{from_units, new_str, units};
use std::cmp::Ordering as Cmp;
use std::fmt::Write;

const MAX_DEPTH: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum JsonKind { Null = 0, Bool = 1, Num = 2, Str = 3, Arr = 4, Obj = 5 }

unsafe fn kind(v: u64) -> JsonKind {
    if v == NULLISH { return JsonKind::Null }
    if v == FALSE || v == TRUE { return JsonKind::Bool }
    match tag(v as *mut u64) {
        NUM => JsonKind::Num,
        STR | WSTR => JsonKind::Str,
        ARR => JsonKind::Arr,
        _ => JsonKind::Obj,
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_json_case(
    is_null: u64,
    is_bool: u64,
    is_num: u64,
    is_str: u64,
    is_arr: u64,
    is_obj: u64,
    j: u64,
) -> u64 {
    match kind(j) {
        JsonKind::Null => { inc(is_null); rt_apply(is_null, UNIT) }
        JsonKind::Bool => { inc(is_bool); rt_apply(is_bool, j) }
        JsonKind::Num => { inc(is_num); inc(j); rt_apply(is_num, j) }
        JsonKind::Str => { inc(is_str); inc(j); rt_apply(is_str, j) }
        JsonKind::Arr => { inc(is_arr); inc(j); rt_apply(is_arr, j) }
        JsonKind::Obj => { inc(is_obj); inc(j); rt_apply(is_obj, j) }
    }
}

unsafe fn cmp_json(a: u64, b: u64) -> Cmp {
    let (ka, kb) = (kind(a), kind(b));
    if ka != kb { return ka.cmp(&kb) }
    match ka {
        JsonKind::Null => Cmp::Equal,
        JsonKind::Bool => {
            if a == b { Cmp::Equal } else if a == FALSE { Cmp::Less } else { Cmp::Greater }
        }
        JsonKind::Num => {
            let (x, y) = (num(a), num(b));
            if x == y { Cmp::Equal } else if x < y { Cmp::Less } else { Cmp::Greater }
        }
        JsonKind::Str => units(a).iter().cmp(units(b).iter()),
        JsonKind::Arr => {
            let (ea, eb) = (elems(a), elems(b));
            for (&x, &y) in ea.iter().zip(eb.iter()) {
                let c = cmp_json(x, y);
                if c != Cmp::Equal { return c }
            }
            ea.len().cmp(&eb.len())
        }
        JsonKind::Obj => {
            let (pa, pb) = (obj_pairs(a), obj_pairs(b));
            let (la, lb) = (pa.len() / 2, pb.len() / 2);
            if la != lb { return la.cmp(&lb) }
            let mut entries_a: Vec<(Vec<u16>, u64)> = pa.chunks_exact(2).map(|c| (units(c[0]).to_vec(), c[1])).collect();
            let mut entries_b: Vec<(Vec<u16>, u64)> = pb.chunks_exact(2).map(|c| (units(c[0]).to_vec(), c[1])).collect();
            entries_a.sort_by(|x, y| x.0.cmp(&y.0));
            entries_b.sort_by(|x, y| x.0.cmp(&y.0));
            for ((ka, va), (kb, vb)) in entries_a.iter().zip(entries_b.iter()) {
                match ka.cmp(kb) {
                    // Key present in b before any remaining key of a means a lacks kb -> LT (and vice versa),
                    // matching argonaut-core's sorted union check.
                    Cmp::Less => return Cmp::Greater,
                    Cmp::Greater => return Cmp::Less,
                    Cmp::Equal => {
                        let c = cmp_json(*va, *vb);
                        if c != Cmp::Equal { return c }
                    }
                }
            }
            Cmp::Equal
        }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_json_compare(eq: u64, gt: u64, lt: u64, a: u64, b: u64) -> u64 {
    let r = match cmp_json(a, b) {
        Cmp::Equal => eq,
        Cmp::Greater => gt,
        Cmp::Less => lt,
    };
    inc(r);
    r
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_json_stringify(j: u64) -> u64 {
    let mut out = Vec::new();
    write_json(&mut out, j, 0, 0);
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_json_stringify_indent(indent: u64, j: u64) -> u64 {
    let space = ((indent as i64) >> 1).clamp(0, 10) as usize;
    let mut out = Vec::new();
    write_json(&mut out, j, space, 0);
    from_units(&out)
}

fn push_ascii(out: &mut Vec<u16>, s: &str) {
    out.extend(s.bytes().map(|b| b as u16));
}

fn push_hex_escape(out: &mut Vec<u16>, u: u16) {
    let mut s = String::with_capacity(6);
    let _ = write!(&mut s, "\\u{u:04x}");
    push_ascii(out, &s);
}

unsafe fn write_str(out: &mut Vec<u16>, s: u64) {
    let u = units(s).to_vec();
    out.push(b'"' as u16);
    let mut i = 0;
    while i < u.len() {
        let c = u[i];
        match c {
            0x22 => push_ascii(out, "\\\""),
            0x5C => push_ascii(out, "\\\\"),
            0x08 => push_ascii(out, "\\b"),
            0x0C => push_ascii(out, "\\f"),
            0x0A => push_ascii(out, "\\n"),
            0x0D => push_ascii(out, "\\r"),
            0x09 => push_ascii(out, "\\t"),
            c if c < 0x20 => push_hex_escape(out, c),
            0xD800..=0xDBFF if i + 1 < u.len() && (0xDC00..=0xDFFF).contains(&u[i + 1]) => {
                out.push(c);
                out.push(u[i + 1]);
                i += 1;
            }
            0xD800..=0xDFFF => push_hex_escape(out, c),
            _ => out.push(c),
        }
        i += 1;
    }
    out.push(b'"' as u16);
}

unsafe fn write_json(out: &mut Vec<u16>, v: u64, space: usize, depth: usize) {
    match kind(v) {
        JsonKind::Null => push_ascii(out, "null"),
        JsonKind::Bool => push_ascii(out, if v == TRUE { "true" } else { "false" }),
        JsonKind::Num => {
            let x = num(v);
            if x.is_finite() { push_ascii(out, &js_number(x)) } else { push_ascii(out, "null") }
        }
        JsonKind::Str => write_str(out, v),
        JsonKind::Arr => {
            let es = elems(v);
            if es.is_empty() { push_ascii(out, "[]"); return }
            out.push(b'[' as u16);
            for (i, &e) in es.iter().enumerate() {
                if i > 0 { out.push(b',' as u16); }
                if space > 0 {
                    out.push(b'\n' as u16);
                    for _ in 0..(depth + 1) * space { out.push(b' ' as u16); }
                }
                write_json(out, e, space, depth + 1);
            }
            if space > 0 {
                out.push(b'\n' as u16);
                for _ in 0..depth * space { out.push(b' ' as u16); }
            }
            out.push(b']' as u16);
        }
        JsonKind::Obj => {
            let ps = obj_pairs(v);
            if ps.is_empty() { push_ascii(out, "{}"); return }
            out.push(b'{' as u16);
            for (i, c) in ps.chunks_exact(2).enumerate() {
                if i > 0 { out.push(b',' as u16); }
                if space > 0 {
                    out.push(b'\n' as u16);
                    for _ in 0..(depth + 1) * space { out.push(b' ' as u16); }
                }
                write_str(out, c[0]);
                out.push(b':' as u16);
                if space > 0 { out.push(b' ' as u16); }
                write_json(out, c[1], space, depth + 1);
            }
            if space > 0 {
                out.push(b'\n' as u16);
                for _ in 0..depth * space { out.push(b' ' as u16); }
            }
            out.push(b'}' as u16);
        }
    }
}

struct Parser<'a> {
    u: &'a [u16],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.u.len() && matches!(self.u[self.pos], 0x20 | 0x09 | 0x0A | 0x0D) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u16> { self.u.get(self.pos).copied() }

    fn eat(&mut self, ch: u8) -> bool {
        if self.peek() == Some(ch as u16) { self.pos += 1; true } else { false }
    }

    fn eat_ascii(&mut self, s: &str) -> bool {
        let b = s.as_bytes();
        if self.pos + b.len() > self.u.len() { return false }
        for (i, &c) in b.iter().enumerate() {
            if self.u[self.pos + i] != c as u16 { return false }
        }
        self.pos += b.len();
        true
    }

    unsafe fn parse_value(&mut self, depth: usize) -> Result<u64, String> {
        if depth > MAX_DEPTH { return Err("Maximum nesting depth exceeded".into()) }
        self.skip_ws();
        let Some(c) = self.peek() else { return Err("Unexpected end of JSON input".into()) };
        match c {
            b if b == b'n' as u16 => {
                if self.eat_ascii("null") { Ok(NULLISH) } else { Err("Unexpected token in JSON".into()) }
            }
            b if b == b't' as u16 => {
                if self.eat_ascii("true") { Ok(TRUE) } else { Err("Unexpected token in JSON".into()) }
            }
            b if b == b'f' as u16 => {
                if self.eat_ascii("false") { Ok(FALSE) } else { Err("Unexpected token in JSON".into()) }
            }
            b if b == b'"' as u16 => self.parse_string(),
            b if b == b'[' as u16 => self.parse_array(depth + 1),
            b if b == b'{' as u16 => self.parse_object(depth + 1),
            b if b == b'-' as u16 || (b'0' as u16..=b'9' as u16).contains(&b) => self.parse_number(),
            _ => Err(format!("Unexpected token '{}' in JSON at position {}", char::from_u32(c as u32).unwrap_or('?'), self.pos)),
        }
    }

    fn parse_string_units(&mut self) -> Result<Vec<u16>, String> {
        self.pos += 1; // opening '"'
        let mut out = Vec::new();
        while self.pos < self.u.len() {
            let c = self.u[self.pos];
            self.pos += 1;
            match c {
                0x22 => return Ok(out),
                0x5C => {
                    let Some(esc) = self.peek() else { return Err("Unterminated escape in JSON string".into()) };
                    self.pos += 1;
                    match esc {
                        0x22 | 0x5C | 0x2F => out.push(esc),
                        0x62 => out.push(0x08),
                        0x66 => out.push(0x0C),
                        0x6E => out.push(0x0A),
                        0x72 => out.push(0x0D),
                        0x74 => out.push(0x09),
                        0x75 => {
                            if self.pos + 4 > self.u.len() { return Err("Bad Unicode escape in JSON".into()) }
                            let mut val: u16 = 0;
                            for i in 0..4 {
                                let d = self.u[self.pos + i];
                                let hex = match d {
                                    0x30..=0x39 => (d - 0x30) as u16,
                                    0x61..=0x66 => (d - 0x61 + 10) as u16,
                                    0x41..=0x46 => (d - 0x41 + 10) as u16,
                                    _ => return Err("Bad Unicode escape in JSON".into()),
                                };
                                val = (val << 4) | hex;
                            }
                            self.pos += 4;
                            out.push(val);
                        }
                        _ => return Err("Bad escaped character in JSON".into()),
                    }
                }
                c if c < 0x20 => return Err("Bad control character in string literal in JSON".into()),
                _ => out.push(c),
            }
        }
        Err("Unterminated string in JSON".into())
    }

    unsafe fn parse_string(&mut self) -> Result<u64, String> {
        let u = self.parse_string_units()?;
        Ok(from_units(&u))
    }

    unsafe fn parse_number(&mut self) -> Result<u64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-' as u16) { self.pos += 1; }
        match self.peek() {
            Some(c) if c == b'0' as u16 => { self.pos += 1; }
            Some(c) if (b'1' as u16..=b'9' as u16).contains(&c) => {
                while self.peek().is_some_and(|d| (b'0' as u16..=b'9' as u16).contains(&d)) { self.pos += 1; }
            }
            _ => return Err("No number after minus sign in JSON".into()),
        }
        if self.peek() == Some(b'.' as u16) {
            self.pos += 1;
            if !self.peek().is_some_and(|d| (b'0' as u16..=b'9' as u16).contains(&d)) {
                return Err("Unterminated fractional number in JSON".into());
            }
            while self.peek().is_some_and(|d| (b'0' as u16..=b'9' as u16).contains(&d)) { self.pos += 1; }
        }
        if matches!(self.peek(), Some(c) if c == b'e' as u16 || c == b'E' as u16) {
            self.pos += 1;
            if matches!(self.peek(), Some(c) if c == b'+' as u16 || c == b'-' as u16) { self.pos += 1; }
            if !self.peek().is_some_and(|d| (b'0' as u16..=b'9' as u16).contains(&d)) {
                return Err("Exponent part is missing a number in JSON".into());
            }
            while self.peek().is_some_and(|d| (b'0' as u16..=b'9' as u16).contains(&d)) { self.pos += 1; }
        }
        let ascii: Vec<u8> = self.u[start..self.pos].iter().map(|&u| u as u8).collect();
        let s = std::str::from_utf8(&ascii).map_err(|e| e.to_string())?;
        let n: f64 = s.parse().map_err(|_| "Invalid number in JSON".to_string())?;
        Ok(boxed(n))
    }

    unsafe fn parse_array(&mut self, depth: usize) -> Result<u64, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if !self.eat(b']') {
            loop {
                match self.parse_value(depth) {
                    Ok(v) => items.push(v),
                    Err(e) => {
                        for v in items { dec(v); }
                        return Err(e);
                    }
                }
                self.skip_ws();
                if self.eat(b',') { continue }
                if self.eat(b']') { break }
                for v in items { dec(v); }
                return Err("Expected ',' or ']' after array element in JSON".into());
            }
        }
        let p = rt_alloc(ARR, 1 + items.len() as u64);
        *p.add(1) = items.len() as u64;
        if !items.is_empty() {
            std::ptr::copy_nonoverlapping(items.as_ptr(), p.add(2), items.len());
        }
        Ok(p as u64)
    }

    unsafe fn parse_object(&mut self, depth: usize) -> Result<u64, String> {
        self.pos += 1; // '{'
        let mut keys: Vec<Vec<u16>> = Vec::new();
        let mut pairs: Vec<u64> = Vec::new();
        let cleanup = |pairs: Vec<u64>| {
            for w in pairs { dec(w); }
        };
        self.skip_ws();
        if !self.eat(b'}') {
            loop {
                self.skip_ws();
                if self.peek() != Some(b'"' as u16) {
                    cleanup(pairs);
                    return Err("Expected property name or '}' in JSON".into());
                }
                let ku = match self.parse_string_units() {
                    Ok(u) => u,
                    Err(e) => { cleanup(pairs); return Err(e) }
                };
                self.skip_ws();
                if !self.eat(b':') {
                    cleanup(pairs);
                    return Err("Expected ':' after property name in JSON".into());
                }
                let val = match self.parse_value(depth) {
                    Ok(v) => v,
                    Err(e) => { cleanup(pairs); return Err(e) }
                };
                if let Some(idx) = keys.iter().position(|existing| existing == &ku) {
                    let old = pairs[2 * idx + 1];
                    pairs[2 * idx + 1] = val;
                    dec(old);
                } else {
                    let k = from_units(&ku);
                    keys.push(ku);
                    pairs.push(k);
                    pairs.push(val);
                }
                self.skip_ws();
                if self.eat(b',') { continue }
                if self.eat(b'}') { break }
                cleanup(pairs);
                return Err("Expected ',' or '}' after property value in JSON".into());
            }
        }
        Ok(new_obj(&pairs))
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_json_parse(fail: u64, succ: u64, s: u64) -> u64 {
    let u = units(s).to_vec();
    let mut p = Parser { u: &u, pos: 0 };
    let res = p.parse_value(0).and_then(|v| {
        p.skip_ws();
        if p.pos < p.u.len() {
            dec(v);
            Err(format!("Unexpected non-whitespace character after JSON at position {}", p.pos))
        } else {
            Ok(v)
        }
    });
    match res {
        Ok(v) => { inc(succ); rt_apply(succ, v) }
        Err(msg) => {
            let e = new_str(&[msg.as_bytes()]);
            inc(fail);
            rt_apply(fail, e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn parse_raw(s: &str) -> Result<u64, ()> {
        let j = new_str(&[s.as_bytes()]);
        let u = units(j).to_vec();
        dec(j);
        let mut p = Parser { u: &u, pos: 0 };
        p.parse_value(0)
            .and_then(|v| {
                p.skip_ws();
                if p.pos < p.u.len() { dec(v); Err("trailing".into()) } else { Ok(v) }
            })
            .map_err(|_| ())
    }

    unsafe fn str_text(s: u64) -> String {
        let t = crate::string::text(s);
        dec(s);
        t
    }

    #[test]
    fn json_roundtrip_and_compare() {
        unsafe {
            let raw = r#"{"b":[null,true,false,-0,1.5,"a\nb\"\\","\u0001\uD83D\uDE00\uD800"],"a":{"k":2},"a":{"k":3}}"#;
            let v = parse_raw(raw).unwrap();
            let s = str_text(rt_json_stringify(v));
            assert_eq!(s, r#"{"b":[null,true,false,0,1.5,"a\nb\"\\","\u0001😀\ud800"],"a":{"k":3}}"#);
            let ind = str_text(rt_json_stringify_indent(imm(2), v));
            assert!(ind.contains("  \"b\": [\n    null,"));
            let ind_cap = str_text(rt_json_stringify_indent(imm(20), v));
            let ind_ten = str_text(rt_json_stringify_indent(imm(10), v));
            assert_eq!(ind_cap, ind_ten);
            assert_eq!(cmp_json(NULLISH, FALSE), Cmp::Less);
            assert_eq!(cmp_json(FALSE, TRUE), Cmp::Less);
            let v2 = parse_raw(&s).unwrap();
            assert_eq!(cmp_json(v, v2), Cmp::Equal);
            dec(v);
            dec(v2);

            for bad in ["", "{", "[1,2", r#"{"a":1,"b":}"#, "01", r#""unterminated"#, r#""\u12""#, "[1] trailing"] {
                assert!(parse_raw(bad).is_err(), "expected failure for {bad}");
            }
        }
    }
}
