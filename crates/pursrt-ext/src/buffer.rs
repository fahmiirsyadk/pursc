//! Node's `Buffer`. A buffer is either a cell `[header][byte length, raw][bytes]` with the reserved tag BUF, or a
//! view `[header][the BUF cell, counted][byte offset, raw][byte length, raw]` with the tag BUFV that `slice` makes
//! and that shares the bytes of its BUF cell. The reference counter never walks into the bytes. Mutable and
//! immutable buffers are the same cells, and an immutable one is never written. Encodings, byte lengths and
//! numeric reads and writes follow Node's lib/buffer.js.
use super::*;

static mut POOL_SIZE: i64 = 65536;

/// The BUF cell holding buffer `b`'s bytes, and the byte offset and length of `b` within it.
pub(crate) unsafe fn span(b: u64) -> (u64, usize, usize) {
    let p = b as *mut u64;
    if tag(p) == BUFV { (*p.add(1), *p.add(2) as usize, *p.add(3) as usize) } else { (b, 0, *p.add(1) as usize) }
}

unsafe fn raw(b: u64) -> (*mut u8, usize) {
    let (cell, off, n) = span(b);
    ((cell as *mut u8).add(16 + off), n)
}

pub(crate) unsafe fn data<'a>(b: u64) -> &'a [u8] {
    let (p, n) = raw(b);
    std::slice::from_raw_parts(p, n)
}

pub(crate) unsafe fn data_mut<'a>(b: u64) -> &'a mut [u8] {
    let (p, n) = raw(b);
    std::slice::from_raw_parts_mut(p, n)
}

pub(crate) unsafe fn new_buf(parts: &[&[u8]]) -> u64 {
    let len: usize = parts.iter().map(|b| b.len()).sum();
    let p = rt_alloc(BUF, 1 + len.div_ceil(8) as u64);
    *p.add(1) = len as u64;
    let mut d = p.add(2) as *mut u8;
    for b in parts {
        std::ptr::copy_nonoverlapping(b.as_ptr(), d, b.len());
        d = d.add(b.len());
    }
    p as u64
}

unsafe fn zeros(n: usize) -> u64 { new_buf(&[&vec![0u8; n]]) }

/// A view of bytes `[start, end)` of buffer `b`, which holds a reference to the BUF cell it shares.
pub(crate) unsafe fn view(b: u64, start: usize, end: usize) -> u64 {
    let (cell, off, _) = span(b);
    inc(cell);
    let p = rt_alloc(BUFV, 3);
    *p.add(1) = cell;
    *p.add(2) = (off + start) as u64;
    *p.add(3) = (end - start) as u64;
    p as u64
}

pub(crate) unsafe fn num(x: f64) -> u64 {
    let p = rt_alloc(NUM, 1);
    *p.add(1) = x.to_bits();
    p as u64
}

pub(crate) unsafe fn num_of(n: u64) -> f64 { f64::from_bits(*(n as *const u64).add(1)) }

pub(crate) fn int_of(v: u64) -> i64 { (v as i64) >> 1 }

/// Node's `slice` and `copy` clamp an index to `0..=len`.
fn clamp(i: i64, len: usize) -> usize { i.clamp(0, len as i64) as usize }

/// Node's `subarray` and `slice` index: a negative index counts from the end.
fn relative(i: i64, len: usize) -> usize {
    if i < 0 { (len as i64 + i).max(0) as usize } else { (i as usize).min(len) }
}

#[derive(Clone, Copy)]
pub(crate) enum Enc { Utf8, Ascii, Latin1, Utf16Le, Hex, Base64, Base64Url }

pub(crate) fn encoding(name: &[u8]) -> Enc {
    match name.to_ascii_lowercase().as_slice() {
        b"utf8" | b"utf-8" => Enc::Utf8,
        b"ascii" => Enc::Ascii,
        b"latin1" | b"binary" => Enc::Latin1,
        b"utf16le" | b"ucs2" | b"ucs-2" | b"utf-16le" => Enc::Utf16Le,
        b"hex" => Enc::Hex,
        b"base64" => Enc::Base64,
        b"base64url" => Enc::Base64Url,
        _ => throw("Unknown encoding"),
    }
}

/// The bytes of `text` in `enc`. Latin1 and ASCII keep the low byte of each UTF-16 code unit.
pub(crate) fn encode(text: &[u8], enc: Enc) -> Vec<u8> {
    match enc {
        Enc::Utf8 => text.to_vec(),
        Enc::Latin1 | Enc::Ascii => String::from_utf8_lossy(text).encode_utf16().map(|u| u as u8).collect(),
        Enc::Utf16Le => String::from_utf8_lossy(text).encode_utf16().flat_map(u16::to_le_bytes).collect(),
        Enc::Hex => text.chunks_exact(2).map_while(|p| Some((hex_digit(p[0])? << 4) | hex_digit(p[1])?)).collect(),
        Enc::Base64 | Enc::Base64Url => base64_decode(text),
    }
}

fn hex_digit(c: u8) -> Option<u8> { (c as char).to_digit(16).map(|d| d as u8) }

/// Node's lenient base64 decoder: either alphabet, other characters skipped, decoding stops at `=`.
fn base64_decode(s: &[u8]) -> Vec<u8> {
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = ((acc << 6) | v as u32) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn base64_encode(b: &[u8], url: bool) -> Vec<u8> {
    let alphabet: &[u8; 64] = if url { b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_" } else { b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/" };
    let mut out = vec![];
    for chunk in b.chunks(3) {
        let n = chunk.len();
        let v = chunk.iter().enumerate().fold(0u32, |a, (i, &c)| a | (c as u32) << (16 - 8 * i));
        out.extend((0..=n).map(|i| alphabet[(v >> (18 - 6 * i) & 63) as usize]));
        if !url {
            out.extend(std::iter::repeat_n(b'=', 3 - n));
        }
    }
    out
}

/// The UTF-8 text of bytes `b` read in `enc`, as Node's `toString` decodes them.
pub(crate) fn decode(b: &[u8], enc: Enc) -> Vec<u8> {
    match enc {
        Enc::Utf8 => String::from_utf8_lossy(b).into_owned().into_bytes(),
        Enc::Ascii => b.iter().map(|&c| (c & 0x7f) as char).collect::<String>().into_bytes(),
        Enc::Latin1 => b.iter().map(|&c| c as char).collect::<String>().into_bytes(),
        Enc::Utf16Le => {
            let units: Vec<u16> = b.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
            String::from_utf16_lossy(&units).into_bytes()
        }
        Enc::Hex => b.iter().map(|c| format!("{c:02x}")).collect::<String>().into_bytes(),
        Enc::Base64 => base64_encode(b, false),
        Enc::Base64Url => base64_encode(b, true),
    }
}

/// Node's `byteLength` for a string: the bytes `encode` would write, computed from the string alone.
fn byte_length(s: &[u8], enc: &[u8]) -> usize {
    let text = String::from_utf8_lossy(s);
    match encoding(enc) {
        Enc::Utf8 => s.len(),
        Enc::Latin1 | Enc::Ascii => text.encode_utf16().count(),
        Enc::Utf16Le => 2 * text.encode_utf16().count(),
        Enc::Hex => s.len() >> 1,
        Enc::Base64 | Enc::Base64Url => {
            let mut n = s.len();
            if n > 0 && s[n - 1] == b'=' { n -= 1 }
            if n > 1 && s[n - 1] == b'=' { n -= 1 }
            (n * 3) >> 2
        }
    }
}

/// `<Buffer 01 02>`, as Node's inspect shows it: at most 50 bytes, then the count of the rest.
fn show(b: &[u8]) -> Vec<u8> {
    let hex: Vec<String> = b.iter().take(50).map(|c| format!("{c:02x}")).collect();
    let mut s = hex.join(" ");
    if b.len() > 50 {
        let rest = b.len() - 50;
        s += &format!(" ... {rest} more byte{}", if rest > 1 { "s" } else { "" });
    }
    format!("<Buffer {s}>").into_bytes()
}

/// `(name, little-endian)` of a numeric type name such as `UInt16BE`.
fn num_type(name: &[u8]) -> (&[u8], bool) {
    match name.strip_suffix(b"LE") {
        Some(base) => (base, true),
        None => (name.strip_suffix(b"BE").unwrap_or(name), false),
    }
}

fn width(base: &[u8]) -> usize {
    match base {
        b"UInt8" | b"Int8" => 1,
        b"UInt16" | b"Int16" => 2,
        b"UInt32" | b"Int32" | b"Float" => 4,
        b"Double" => 8,
        _ => throw("unknown numeric buffer type"),
    }
}

fn bounds(off: i64, w: usize, len: usize) -> usize {
    if off < 0 || (off as usize).checked_add(w).is_none_or(|e| e > len) {
        throw("The value of \"offset\" is out of range")
    }
    off as usize
}

unsafe fn read_num(name: &[u8], b: &[u8], off: i64) -> f64 {
    let (base, le) = num_type(name);
    let w = width(base);
    let off = bounds(off, w, b.len());
    let mut bytes = b[off..off + w].to_vec();
    if !le { bytes.reverse() }
    let mut word = [0u8; 8];
    word[..w].copy_from_slice(&bytes);
    let u = u64::from_le_bytes(word);
    let shift = 64 - 8 * w as u32;
    match base {
        b"Int8" | b"Int16" | b"Int32" => ((u << shift) as i64 >> shift) as f64,
        b"Float" => f32::from_bits(u as u32) as f64,
        b"Double" => f64::from_bits(u),
        _ => u as f64,
    }
}

fn write_num(name: &[u8], b: &mut [u8], value: f64, off: i64) {
    let (base, le) = num_type(name);
    let w = width(base);
    let off = bounds(off, w, b.len());
    let u = match base {
        b"Float" => (value as f32).to_bits() as u64,
        b"Double" => value.to_bits(),
        _ => value as i64 as u64,
    };
    let mut bytes = u.to_le_bytes()[..w].to_vec();
    if !le { bytes.reverse() }
    b[off..off + w].copy_from_slice(&bytes);
}

unsafe fn elems_bytes(arr: u64) -> Vec<u8> {
    elems(arr).iter().map(|&x| int_of(x) as u8).collect()
}

unsafe fn ord(c: std::cmp::Ordering) -> u64 { imm(c as i64) }

/// Copies `[start, end)` of the source into `target` at `at`, as Node's `copy` does.
unsafe fn copy_range(src: u64, start: i64, end: i64, targ: u64, at: i64) -> u64 {
    let (sp, slen) = raw(src);
    let (tp, tlen) = raw(targ);
    let (start, end) = (clamp(start, slen), clamp(end, slen));
    let at = clamp(at, tlen);
    if start >= end || at >= tlen { return imm(0) }
    let n = (end - start).min(tlen - at);
    std::ptr::copy(sp.add(start), tp.add(at), n);
    imm(n as i64)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_alloc(size: u64) -> u64 { zeros(int_of(size).max(0) as usize) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_from_array(arr: u64) -> u64 { new_buf(&[&elems_bytes(arr)]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_from_array_buffer(ab: u64) -> u64 { new_buf(&[data(ab)]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_to_array_buffer(b: u64) -> u64 { new_buf(&[data(b)]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_from_string(s: u64, enc: u64) -> u64 { new_buf(&[&encode(&utf8(s), encoding(&utf8(enc)))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_show(b: u64) -> u64 { new_str(&[&show(data(b))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_eq(a: u64, b: u64) -> u64 { if data(a) == data(b) { TRUE } else { FALSE } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_compare(a: u64, b: u64) -> u64 { ord(data(a).cmp(data(b))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_read(name: u64, off: u64, b: u64) -> u64 { num(read_num(&utf8(name), data(b), int_of(off))) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_read_string(enc: u64, start: u64, end: u64, b: u64) -> u64 {
    let d = data(b);
    let (s, e) = (clamp(int_of(start), d.len()), clamp(int_of(end), d.len()));
    new_str(&[&decode(&d[s..e.max(s)], encoding(&utf8(enc)))])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_to_string(enc: u64, b: u64) -> u64 { new_str(&[&decode(data(b), encoding(&utf8(enc)))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_to_array(b: u64) -> u64 {
    let d = data(b);
    let p = rt_alloc(ARR, 1 + d.len() as u64);
    *p.add(1) = d.len() as u64;
    for (i, &c) in d.iter().enumerate() { *p.add(2 + i) = imm(c as i64) }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_get_at_offset(off: u64, b: u64) -> u64 {
    match data(b).get(int_of(off) as usize) {
        Some(&c) if int_of(off) >= 0 => imm(c as i64),
        _ => NULLISH,
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_slice(start: u64, end: u64, b: u64) -> u64 {
    let n = span(b).2;
    let (s, e) = (relative(int_of(start), n), relative(int_of(end), n));
    view(b, s, e.max(s))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_concat(arr: u64) -> u64 {
    let parts: Vec<&[u8]> = elems(arr).iter().map(|&b| data(b)).collect();
    new_buf(&parts)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_concat_to_length(arr: u64, total: u64) -> u64 {
    let mut all: Vec<u8> = elems(arr).iter().flat_map(|&b| data(b).iter().copied()).collect();
    all.resize(int_of(total).max(0) as usize, 0);
    new_buf(&[&all])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_size(b: u64) -> u64 { imm(data(b).len() as i64) }

/// `Pursc.HTTP.Multipart.indexOf needle from b`: where `needle` first starts in `b` at or after `from`, or -1.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_index_of(needle: u64, from: u64, b: u64) -> u64 {
    let (n, h) = (data(needle), data(b));
    let from = int_of(from).clamp(0, h.len() as i64) as usize;
    imm(find(&h[from..], n).map_or(-1, |i| (from + i) as i64))
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    let Some((&first, rest)) = n.split_first() else { return Some(0) };
    let mut i = 0;
    while let Some(p) = h[i..].iter().position(|&c| c == first) {
        let at = i + p;
        if h[at + 1..].starts_with(rest) { return Some(at) }
        i = at + 1;
    }
    None
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_encoding_byte_length(s: u64, enc: u64) -> u64 { imm(byte_length(&utf8(s), &utf8(enc)) as i64) }


crate::effect_fn!(rt_buffer_compare_parts, compare_parts_code(src, target, ts, te, ss, se) {
    let (s, t) = (data(src), data(target));
    let (ss, se) = (clamp(int_of(ss), s.len()), clamp(int_of(se), s.len()));
    let (ts, te) = (clamp(int_of(ts), t.len()), clamp(int_of(te), t.len()));
    ord(s[ss..se.max(ss)].cmp(&t[ts..te.max(ts)]))
});

crate::effect_fn!(rt_buffer_alloc_unsafe_slow, alloc_unsafe_slow_code(size) { zeros(int_of(size).max(0) as usize) });

crate::effect_fn!(rt_buffer_alloc_unsafe, alloc_unsafe_code(size) { zeros(int_of(size).max(0) as usize) });

crate::effect_fn!(rt_buffer_freeze, freeze_code(b) { new_buf(&[data(b)]) });

crate::effect_fn!(rt_buffer_write, write_code(name, value, off, b) {
    write_num(&utf8(name), data_mut(b), num_of(value), int_of(off));
    UNIT
});

crate::effect_fn!(rt_buffer_write_string, write_string_code(enc, off, len, value, b) {
    let enc = encoding(&utf8(enc));
    let encoded = encode(&utf8(value), enc);
    let out = data_mut(b);
    let off = (int_of(off) as usize).min(out.len());
    let room = out.len().saturating_sub(off).min(int_of(len).max(0) as usize);
    let mut n = room.min(encoded.len());
    if let Enc::Utf8 = enc {
        while n > 0 && n < encoded.len() && encoded[n] & 0xC0 == 0x80 { n -= 1 }
    }
    out[off..off + n].copy_from_slice(&encoded[..n]);
    imm(n as i64)
});

crate::effect_fn!(rt_buffer_set_at_offset, set_at_offset_code(value, off, b) {
    if let Some(c) = data_mut(b).get_mut(int_of(off) as usize) { *c = int_of(value) as u8 }
    UNIT
});

crate::effect_fn!(rt_buffer_copy, copy_code(start, end, src, at, targ) {
    copy_range(src, int_of(start), int_of(end), targ, int_of(at))
});

crate::effect_fn!(rt_buffer_fill, fill_code(octet, start, end, b) {
    let d = data_mut(b);
    let (s, e) = (clamp(int_of(start), d.len()), clamp(int_of(end), d.len()));
    d[s..e.max(s)].fill(int_of(octet) as u8);
    UNIT
});

crate::effect_fn!(rt_buffer_thaw, thaw_code(b) { new_buf(&[data(b)]) });

crate::effect_fn!(rt_buffer_set_pool_size, set_pool_size_code(size) {
    POOL_SIZE = int_of(size);
    UNIT
});

crate::effect_fn!(rt_buffer_swap16, swap16_code(b) { swap(b, 2) });

crate::effect_fn!(rt_buffer_swap32, swap32_code(b) { swap(b, 4) });

crate::effect_fn!(rt_buffer_swap64, swap64_code(b) { swap(b, 8) });

unsafe fn swap(b: u64, w: usize) -> u64 {
    let d = data_mut(b);
    if d.len() % w != 0 { throw(&format!("Buffer size must be a multiple of {}-bits", 8 * w)) }
    for chunk in d.chunks_exact_mut(w) { chunk.reverse() }
    inc(b);
    b
}

crate::effect_fn!(rt_buffer_transcode, transcode_code(b, from, to) {
    let text = decode(data(b), encoding(&utf8(from)));
    let text = String::from_utf8_lossy(&text);
    let units: Vec<u16> = text.encode_utf16().collect();
    let out: Vec<u8> = match encoding(&utf8(to)) {
        Enc::Utf8 => text.as_bytes().to_vec(),
        Enc::Utf16Le => units.iter().flat_map(|u| u.to_le_bytes()).collect(),
        Enc::Ascii => units.iter().map(|&u| if u <= 0x7F { u as u8 } else { b'?' }).collect(),
        Enc::Latin1 => units.iter().map(|&u| if u <= 0xFF { u as u8 } else { b'?' }).collect(),
        Enc::Hex | Enc::Base64 | Enc::Base64Url => throw("transcode: unsupported encoding"),
    };
    new_buf(&[&out])
});

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_buffer_pool_size() -> u64 { effect(pool_size_code, &[]) }

extern "C-unwind" fn pool_size_code(_: u64, _: u64) -> u64 { unsafe { imm(POOL_SIZE) } }

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn find_matches_buffer_index_of() {
        assert_eq!(find(b"ab\r\n--x\r\n--xy", b"\r\n--xy"), Some(7));
        assert_eq!(find(b"\r\n--", b"\r\n--x"), None);
        assert_eq!(find(b"aaab", b"aab"), Some(1));
        assert_eq!(find(b"abc", b""), Some(0));
        assert_eq!(find(b"", b"a"), None);
    }
}
