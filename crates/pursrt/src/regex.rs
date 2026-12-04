//! `Data.String.Regex` with JavaScript's semantics, on fancy-regex. A `Regex` is a cell `[lastIndex, pattern]` of
//! immediates: `pattern` indexes `PATTERNS`, so the cell holds no heap references, and `lastIndex` is mutable as it is
//! in JS. JS patterns are translated to fancy-regex syntax: classes become explicit ranges, `\d \w \s \b .` keep their
//! JS meaning, and every literal is an escape. Matching runs on a UTF-8 copy of the units, and positions and captured
//! substrings are mapped back to UTF-16 units, so the substrings keep their lone surrogates.
use super::*;
use crate::array::Parts;
use crate::registry::label;
use crate::string::{array, from_units, maybe, throw, units};
use std::collections::HashMap;

const G: u8 = 1;
const I: u8 = 2;
const M: u8 = 4;
const S: u8 = 8;
const Y: u8 = 16;
const U: u8 = 32;
const FLAG_CHARS: [(u8, char); 6] = [(G, 'g'), (I, 'i'), (M, 'm'), (S, 's'), (U, 'u'), (Y, 'y')];
/// Labels of the `RegexFlagsRec` fields that `flags` builds.
const FLAG_LABELS: [(i64, u8); 6] = [(label::MULTILINE as i64, M), (label::IGNORE_CASE as i64, I), (label::GLOBAL as i64, G), (label::DOT_ALL as i64, S), (label::STICKY as i64, Y), (label::UNICODE as i64, U)];

const WORD: &[(u32, u32)] = &[(0x30, 0x39), (0x41, 0x5a), (0x5f, 0x5f), (0x61, 0x7a)];
const DIGIT: &[(u32, u32)] = &[(0x30, 0x39)];
const SPACE: &[(u32, u32)] = &[(9, 13), (32, 32), (0xa0, 0xa0), (0x1680, 0x1680), (0x2000, 0x200a), (0x2028, 0x2029), (0x202f, 0x202f), (0x205f, 0x205f), (0x3000, 0x3000), (0xfeff, 0xfeff)];
const LINE_END: &[(u32, u32)] = &[(0xa, 0xa), (0xd, 0xd), (0x2028, 0x2029)];

struct Compiled { re: fancy_regex::Regex, flags: u8, source: Vec<u16>, names: Vec<(String, usize)> }

static mut PATTERNS: Vec<Box<Compiled>> = Vec::new();
static mut INDEX: Option<HashMap<(Vec<u16>, u8), usize>> = None;

/// The text of a string as UTF-8 for matching, with the positions of each unit and byte boundary. ASCII text maps to
/// itself, so its tables are empty.
struct Haystack { units: Vec<u16>, text: String, ascii: bool, byte_of: Vec<usize>, unit_of: Vec<usize> }

impl Haystack {
    fn new(units: Vec<u16>) -> Self {
        let text = String::from_utf16_lossy(&units);
        let ascii = text.len() == units.len();
        let (mut byte_of, mut unit_of) = (vec![], vec![]);
        if !ascii {
            byte_of = vec![0; units.len() + 1];
            unit_of = vec![0; text.len() + 1];
            let (mut u, mut b) = (0, 0);
            for c in text.chars() {
                for k in 0..c.len_utf16() { byte_of[u + k] = if k == 0 { b } else { b + c.len_utf8() } }
                for k in 0..c.len_utf8() { unit_of[b + k] = u }
                u += c.len_utf16();
                b += c.len_utf8();
            }
            byte_of[units.len()] = text.len();
            unit_of[text.len()] = units.len();
        }
        Haystack { units, text, ascii, byte_of, unit_of }
    }
    /// The byte offset of unit `u`, or of the next character when `u` is the second unit of a surrogate pair.
    fn byte(&self, u: usize) -> usize { if self.ascii { u } else { self.byte_of[u] } }
    fn unit(&self, b: usize) -> usize { if self.ascii { b } else { self.unit_of[b] } }
}

/// Captured groups as unit ranges; group 0 is the whole match.
type Caps = Vec<Option<(usize, usize)>>;

/// The JS translation of a pattern: classes as explicit ranges, `\d \w \s \b` and `.` with JS's ASCII and line
/// terminator meanings, every literal escaped, and `(?<name>` and `\k<name>` as fancy-regex takes them.
struct Translator<'a> { p: &'a [char], i: usize, flags: u8, out: String }

impl Translator<'_> {
    fn peek(&self, k: usize) -> Option<char> { self.p.get(self.i + k).copied() }
    fn bump(&mut self) -> Option<char> { let c = self.peek(0); self.i += 1; c }

    fn run(&mut self) -> Result<String, String> {
        if self.flags & I != 0 { self.out.push_str("(?i)") }
        while let Some(c) = self.bump() {
            let s = match c {
                '\\' => match self.escape(false)? {
                    Atom::Ch(x) => lit(x),
                    Atom::Set(rs) => set(&rs),
                    Atom::Raw(s) => s,
                },
                '[' => { let rs = self.class()?; set(&rs) }
                '.' => set(&if self.flags & S != 0 { negate(&[]) } else { negate(LINE_END) }),
                '^' => if self.flags & M != 0 { format!("(?:^|(?<={}))", set(LINE_END)) } else { "^".into() },
                '$' => if self.flags & M != 0 { format!("(?:$|(?={}))", set(LINE_END)) } else { "$".into() },
                '(' => self.group()?,
                '{' => self.quantifier().unwrap_or_else(|| lit(c as u32)),
                '*' | '+' | '?' | ')' | '|' => c.to_string(),
                _ => lit(c as u32),
            };
            self.out.push_str(&s);
        }
        Ok(std::mem::take(&mut self.out))
    }

    fn group(&mut self) -> Result<String, String> {
        if self.peek(0) != Some('?') { return Ok("(".into()) }
        Ok(match (self.peek(1), self.peek(2)) {
            (Some(k @ (':' | '=' | '!')), _) => { self.i += 2; format!("(?{k}") }
            (Some('<'), Some(k @ ('=' | '!'))) => { self.i += 3; format!("(?<{k}") }
            (Some('<'), _) => {
                self.i += 2;
                let end = self.p[self.i..].iter().position(|&c| c == '>').ok_or("Invalid capture group name")?;
                let name: String = self.p[self.i..self.i + end].iter().collect();
                self.i += end + 1;
                format!("(?<{name}>")
            }
            _ => return Err("Invalid group".into()),
        })
    }

    /// `{n}`, `{n,}` or `{n,m}` at the position after `{`; anything else is a literal brace, as in JS without `u`.
    fn quantifier(&mut self) -> Option<String> {
        let end = self.p[self.i..].iter().position(|&c| c == '}')? + self.i;
        let body: String = self.p[self.i..end].iter().collect();
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let ok = match body.split_once(',') { None => digits(&body), Some((a, b)) => digits(a) && (b.is_empty() || digits(b)) };
        if !ok { return None }
        self.i = end + 1;
        Some(format!("{{{body}}}"))
    }

    /// The escape after a backslash (already consumed). Outside a class, `\b`, `\B`, backreferences, `\k` and `\p`
    /// are assertions or groups, which come back as `Raw`.
    fn escape(&mut self, in_class: bool) -> Result<Atom, String> {
        let c = self.bump().ok_or("\\ at end of pattern")?;
        Ok(match c {
            'd' => Atom::Set(DIGIT.to_vec()),
            'D' => Atom::Set(negate(DIGIT)),
            'w' => Atom::Set(WORD.to_vec()),
            'W' => Atom::Set(negate(WORD)),
            's' => Atom::Set(SPACE.to_vec()),
            'S' => Atom::Set(negate(SPACE)),
            'b' if in_class => Atom::Ch(8),
            'b' => Atom::Raw(boundary(false)),
            'B' if !in_class => Atom::Raw(boundary(true)),
            'n' => Atom::Ch(10),
            'r' => Atom::Ch(13),
            't' => Atom::Ch(9),
            'v' => Atom::Ch(11),
            'f' => Atom::Ch(12),
            '0' if !self.peek(0).is_some_and(|d| d.is_ascii_digit()) => Atom::Ch(0),
            '1'..='9' if !in_class => {
                let mut n = c.to_digit(10).unwrap_or(0);
                while let Some(d) = self.peek(0).and_then(|d| d.to_digit(10)) { n = n * 10 + d; self.i += 1 }
                Atom::Raw(format!("(?:\\{n})"))
            }
            'c' if self.peek(0).is_some_and(|l| l.is_ascii_alphabetic()) => Atom::Ch(self.bump().unwrap_or('a') as u32 % 32),
            'c' => { self.i -= 1; Atom::Ch(92) }
            'x' => Atom::Ch(self.hex(2).unwrap_or(b'x' as u32)),
            'u' if self.peek(0) == Some('{') && self.flags & U != 0 => {
                self.i += 1;
                let end = self.p[self.i..].iter().position(|&c| c == '}').ok_or("Invalid Unicode escape")?;
                let x = self.p[self.i..self.i + end].iter().collect::<String>();
                self.i += end + 1;
                Atom::Ch(u32::from_str_radix(&x, 16).map_err(|_| "Invalid Unicode escape")?)
            }
            'u' => Atom::Ch(self.hex(4).unwrap_or(b'u' as u32)),
            'k' if !in_class && self.peek(0) == Some('<') => {
                let end = self.p[self.i..].iter().position(|&c| c == '>').ok_or("Invalid named reference")?;
                let name: String = self.p[self.i + 1..self.i + end].iter().collect();
                self.i += end + 1;
                Atom::Raw(format!("(?:\\k<{name}>)"))
            }
            'p' | 'P' if self.flags & U != 0 && self.peek(0) == Some('{') => {
                let end = self.p[self.i..].iter().position(|&c| c == '}').ok_or("Invalid property name")?;
                let body: String = self.p[self.i + 1..self.i + end].iter().collect();
                self.i += end + 1;
                Atom::Raw(format!("\\{c}{{{body}}}"))
            }
            c => Atom::Ch(c as u32),
        })
    }

    fn hex(&mut self, n: usize) -> Option<u32> {
        let digits: String = (0..n).map(|k| self.peek(k)).collect::<Option<String>>()?;
        if !digits.chars().all(|c| c.is_ascii_hexdigit()) { return None }
        self.i += n;
        u32::from_str_radix(&digits, 16).ok()
    }

    fn atom(&mut self, c: char, in_class: bool) -> Result<Atom, String> {
        if c == '\\' { return self.escape(in_class) }
        Ok(Atom::Ch(c as u32))
    }

    /// A class after `[`, as the ranges it matches (already negated when it starts with `^`).
    fn class(&mut self) -> Result<Vec<(u32, u32)>, String> {
        let negated = self.peek(0) == Some('^');
        if negated { self.i += 1 }
        let mut rs = vec![];
        loop {
            let c = self.bump().ok_or("Unterminated character class")?;
            if c == ']' { break }
            match self.atom(c, true)? {
                Atom::Ch(a) if self.peek(0) == Some('-') && self.peek(1).is_some_and(|x| x != ']') => {
                    self.i += 1;
                    let c2 = self.bump().ok_or("Unterminated character class")?;
                    match self.atom(c2, true)? {
                        Atom::Ch(b) if a <= b => rs.push((a, b)),
                        Atom::Ch(_) => return Err("Range out of order in character class".into()),
                        Atom::Set(s) => { rs.extend([(a, a), (45, 45)]); rs.extend(s) }
                        Atom::Raw(_) => return Err("Invalid character class".into()),
                    }
                }
                Atom::Ch(a) => rs.push((a, a)),
                Atom::Set(s) => rs.extend(s),
                Atom::Raw(_) => return Err("Invalid character class".into()),
            }
        }
        Ok(if negated { negate(&rs) } else { rs })
    }
}

enum Atom { Ch(u32), Set(Vec<(u32, u32)>), Raw(String) }

/// The complement of a set of ranges, within the Unicode scalar values.
fn negate(rs: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut rs = rs.to_vec();
    rs.sort();
    let (mut gaps, mut next) = (vec![], 0u32);
    for (lo, hi) in rs {
        if lo > next { gaps.push((next, lo - 1)) }
        next = next.max(hi + 1);
    }
    if next <= 0x10ffff { gaps.push((next, 0x10ffff)) }
    gaps.into_iter().flat_map(|(lo, hi)| {
        let mut out = vec![];
        if lo < 0xd800 { out.push((lo, hi.min(0xd7ff))) }
        if hi > 0xdfff { out.push((lo.max(0xe000), hi)) }
        out
    }).collect()
}

fn lit(x: u32) -> String { format!("\\x{{{x:x}}}") }

fn set(rs: &[(u32, u32)]) -> String {
    if rs.is_empty() { return "(?!)".into() }
    let body: String = rs.iter().map(|&(a, b)| if a == b { lit(a) } else { format!("{}-{}", lit(a), lit(b)) }).collect();
    format!("[{body}]")
}

/// `\b` or `\B` with JS's ASCII word characters: a word character on one side of the position and not the other.
fn boundary(negated: bool) -> String {
    let w = set(WORD);
    if negated { format!("(?:(?<={w})(?={w})|(?<!{w})(?!{w}))") } else { format!("(?:(?<={w})(?!{w})|(?<!{w})(?={w}))") }
}

fn translate(pattern: &str, flags: u8) -> Result<String, String> {
    let chars: Vec<char> = pattern.chars().collect();
    Translator { p: &chars, i: 0, flags, out: String::new() }.run()
}

fn parse_flags(s: &[u16]) -> u8 {
    s.iter().fold(0, |f, &c| f | FLAG_CHARS.iter().find(|(_, ch)| *ch as u32 == c as u32).map_or(0, |&(bit, _)| bit))
}

/// The index of the compiled pattern for `source` and `flags`, compiled on first use.
unsafe fn compile(source: Vec<u16>, flags: u8) -> Result<usize, String> {
    let index = INDEX.get_or_insert_with(HashMap::new);
    if let Some(&i) = index.get(&(source.clone(), flags)) { return Ok(i) }
    let pattern = String::from_utf16(&source).map_err(|_| "Invalid regular expression: lone surrogate in pattern".to_string())?;
    let translated = translate(&pattern, flags).map_err(|e| format!("Invalid regular expression: /{pattern}/: {e}"))?;
    let re = fancy_regex::Regex::new(&translated).map_err(|e| format!("Invalid regular expression: /{pattern}/: {e}"))?;
    let names = re.capture_names().enumerate().filter_map(|(i, n)| n.map(|n| (n.to_string(), i))).collect();
    PATTERNS.push(Box::new(Compiled { re, flags, source: source.clone(), names }));
    index.insert((source, flags), PATTERNS.len() - 1);
    Ok(PATTERNS.len() - 1)
}

unsafe fn int(v: u64) -> usize { (v as i64 >> 1) as usize }

unsafe fn pattern(rx: u64) -> &'static Compiled { &*PATTERNS[int(*(rx as *mut u64).add(2))] }

unsafe fn last_index(rx: u64) -> usize { int(*(rx as *mut u64).add(1)) }

unsafe fn set_last_index(rx: u64, i: usize) { *(rx as *mut u64).add(1) = imm(i as i64) }

fn boolean(b: bool) -> u64 { if b { TRUE } else { FALSE } }

/// The first match at or after unit `from` (exactly at `from` when `sticky`), with the leftmost-first match
/// JavaScript finds there.
unsafe fn find(c: &Compiled, h: &Haystack, from: usize, sticky: bool) -> Option<Caps> {
    if from > h.units.len() { return None }
    let pos = h.byte(from);
    let caps = match c.re.captures_from_pos(&h.text, pos) {
        Ok(Some(caps)) => caps,
        Ok(None) => return None,
        Err(e) => throw(&e.to_string()),
    };
    if sticky && caps.get(0).is_some_and(|m| m.start() != pos) { return None }
    Some((0..c.re.captures_len()).map(|i| caps.get(i).map(|m| (h.unit(m.start()), h.unit(m.end())))).collect())
}

/// RegExpBuiltinExec: a global or sticky regex starts at its `lastIndex` and stores the end of its match there.
unsafe fn exec(rx: u64, h: &Haystack) -> Option<Caps> {
    let c = pattern(rx);
    let stateful = c.flags & (G | Y) != 0;
    let found = find(c, h, if stateful { last_index(rx) } else { 0 }, c.flags & Y != 0);
    if stateful { set_last_index(rx, found.as_ref().map_or(0, |caps| caps[0].map_or(0, |m| m.1))) }
    found
}

fn advance(h: &Haystack, i: usize, unicode: bool) -> usize {
    let u = &h.units;
    let pair = unicode && i + 1 < u.len() && (0xd800..0xdc00).contains(&u[i]) && (0xdc00..0xe000).contains(&u[i + 1]);
    if pair { i + 2 } else { i + 1 }
}

/// The matches `match` and `replace` see: one exec for a plain regex, every match of a global one (empty matches step
/// over one position), each made from the `lastIndex` the previous one left.
unsafe fn matches(rx: u64, h: &Haystack) -> Vec<Caps> {
    let c = pattern(rx);
    if c.flags & G == 0 { return exec(rx, h).into_iter().collect() }
    set_last_index(rx, 0);
    let mut out = vec![];
    while let Some(caps) = exec(rx, h) {
        if let Some((s, e)) = caps[0] {
            if s == e { set_last_index(rx, advance(h, e, c.flags & U != 0)) }
        }
        out.push(caps);
    }
    out
}

fn source_text(p: &[u16]) -> Vec<u16> {
    if p.is_empty() { return "(?:)".encode_utf16().collect() }
    let (mut out, mut escaped) = (vec![], false);
    for &c in p {
        match c {
            0x2f if !escaped => out.extend("\\/".encode_utf16()),
            0xa => out.extend("\\n".encode_utf16()),
            0xd => out.extend("\\r".encode_utf16()),
            0x2028 => out.extend("\\u2028".encode_utf16()),
            0x2029 => out.extend("\\u2029".encode_utf16()),
            _ => out.push(c),
        }
        escaped = c == 0x5c && !escaped;
    }
    out
}

/// `GetSubstitution` for a string replacement: `$$`, `$&`, `` $` ``, `$'`, `$n`, `$nn` and `$<name>`.
fn substitute(out: &mut Vec<u16>, rep: &[u16], h: &Haystack, caps: &Caps, names: &[(String, usize)]) {
    let (s, e) = caps[0].unwrap_or((0, 0));
    let m = caps.len() - 1;
    let part = |g: usize| caps[g].map_or(&[][..], |(a, b)| &h.units[a..b]);
    let at = |k: usize| rep.get(k).copied().unwrap_or(0);
    let (mut i, digit) = (0, |c: u16| (b'0' as u16..=b'9' as u16).contains(&c));
    while i < rep.len() {
        if rep[i] != b'$' as u16 || i + 1 == rep.len() { out.push(rep[i]); i += 1; continue }
        match u8::try_from(at(i + 1)).unwrap_or(0) {
            b'$' => { out.push(b'$' as u16); i += 2 }
            b'&' => { out.extend(&h.units[s..e]); i += 2 }
            b'`' => { out.extend(&h.units[..s]); i += 2 }
            b'\'' => { out.extend(&h.units[e..]); i += 2 }
            b'0'..=b'9' => {
                let one = (at(i + 1) - b'0' as u16) as usize;
                let two = Some(at(i + 2)).filter(|&c| digit(c)).map(|c| one * 10 + (c - b'0' as u16) as usize);
                if let Some(n) = two.filter(|n| (1..=m).contains(n)) {
                    out.extend(part(n));
                    i += 3;
                } else if (1..=m).contains(&one) {
                    out.extend(part(one));
                    i += 2;
                } else {
                    out.push(rep[i]);
                    i += 1;
                }
            }
            b'<' if !names.is_empty() => match rep[i + 2..].iter().position(|&c| c == b'>' as u16) {
                None => { out.push(rep[i]); i += 1 }
                Some(k) => {
                    let name = String::from_utf16_lossy(&rep[i + 2..i + 2 + k]);
                    if let Some(&(_, g)) = names.iter().find(|(n, _)| *n == name) { out.extend(part(g)) }
                    i += k + 3;
                }
            },
            _ => { out.push(rep[i]); i += 1 }
        }
    }
}

/// Replaces every match (of `matches`, in order) with what `piece` writes, copying the text between them.
unsafe fn replace_with(rx: u64, h: &Haystack, mut piece: impl FnMut(&Caps, &mut Vec<u16>)) -> Vec<u16> {
    let (mut out, mut next) = (vec![], 0);
    for caps in matches(rx, h) {
        let (s, e) = caps[0].unwrap_or((0, 0));
        out.extend_from_slice(&h.units[next..s]);
        piece(&caps, &mut out);
        next = e;
    }
    out.extend_from_slice(&h.units[next..]);
    out
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_new(left: u64, right: u64, s1: u64, s2: u64) -> u64 {
    match compile(units(s1).to_vec(), parse_flags(&units(s2).to_vec())) {
        Ok(i) => {
            let p = rt_alloc(REGEX, 2);
            *p.add(1) = imm(0);
            *p.add(2) = imm(i as i64);
            inc(right);
            rt_apply(right, p as u64)
        }
        Err(msg) => {
            inc(left);
            rt_apply(left, from_units(&msg.encode_utf16().collect::<Vec<_>>()))
        }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_source(rx: u64) -> u64 { from_units(&source_text(&pattern(rx).source)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_show(rx: u64) -> u64 {
    let c = pattern(rx);
    let flags: String = FLAG_CHARS.iter().filter(|(bit, _)| c.flags & bit != 0).map(|&(_, ch)| ch).collect();
    let text = format!("/{}/{flags}", String::from_utf16_lossy(&source_text(&c.source)));
    from_units(&text.encode_utf16().collect::<Vec<_>>())
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_flags(rx: u64) -> u64 {
    let c = pattern(rx);
    let p = rt_alloc(REC, 12);
    for (k, &(label, bit)) in FLAG_LABELS.iter().enumerate() {
        *p.add(1 + 2 * k) = label as u64;
        *p.add(2 + 2 * k) = boolean(c.flags & bit != 0);
    }
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_test(rx: u64, s: u64) -> u64 {
    let saved = last_index(rx);
    let found = exec(rx, &Haystack::new(units(s).to_vec())).is_some();
    set_last_index(rx, saved);
    boolean(found)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_match(just: u64, nothing: u64, rx: u64, s: u64) -> u64 {
    let h = Haystack::new(units(s).to_vec());
    let found = matches(rx, &h);
    let whole = pattern(rx).flags & G != 0;
    let mut xs = Parts(vec![]);
    if whole {
        for caps in &found { xs.0.push(maybe(just, nothing, caps[0].map(|(a, b)| from_units(&h.units[a..b])))) }
    } else if let Some(caps) = found.first() {
        for g in caps { xs.0.push(maybe(just, nothing, g.map(|(a, b)| from_units(&h.units[a..b])))) }
    }
    if xs.0.is_empty() { return maybe(just, nothing, None) }
    let arr = array(&xs.0);
    xs.0.clear();
    maybe(just, nothing, Some(arr))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_replace(rx: u64, rep: u64, s: u64) -> u64 {
    let h = Haystack::new(units(s).to_vec());
    let rep = units(rep).to_vec();
    let names = pattern(rx).names.clone();
    from_units(&replace_with(rx, &h, |caps, out| substitute(out, &rep, &h, caps, &names)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_replace_by(just: u64, nothing: u64, rx: u64, f: u64, s: u64) -> u64 {
    let h = Haystack::new(units(s).to_vec());
    let out = replace_with(rx, &h, |caps, out| {
        let (a, b) = caps[0].unwrap_or((0, 0));
        let mut groups = Parts(vec![]);
        for g in &caps[1..] { groups.0.push(maybe(just, nothing, g.map(|(x, y)| from_units(&h.units[x..y])))) }
        inc(f);
        let g = rt_apply(f, from_units(&h.units[a..b]));
        let arr = array(&groups.0);
        groups.0.clear();
        let r = rt_apply(g, arr);
        out.extend(units(r).to_vec());
        dec(r);
    });
    from_units(&out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_search(just: u64, nothing: u64, rx: u64, s: u64) -> u64 {
    let h = Haystack::new(units(s).to_vec());
    let saved = last_index(rx);
    set_last_index(rx, 0);
    let found = exec(rx, &h);
    set_last_index(rx, saved);
    maybe(just, nothing, found.and_then(|caps| caps[0]).map(|(a, _)| imm(a as i64)))
}

/// String.prototype.split through a sticky copy of the regex: the next match is the leftmost one at or after `q`,
/// and an empty match at the previous piece's end steps over one unit, as the spec's splitter does.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_regex_split(rx: u64, s: u64) -> u64 {
    let c = pattern(rx);
    let h = Haystack::new(units(s).to_vec());
    let n = h.units.len();
    let mut out = vec![];
    if n == 0 {
        let whole = if find(c, &h, 0, true).is_some() { vec![] } else { vec![from_units(&[])] };
        return array(&whole);
    }
    let (mut p, mut q) = (0, 0);
    while q < n {
        let Some(caps) = find(c, &h, q, false) else { break };
        let Some((qs, e)) = caps[0] else { break };
        if qs >= n { break }
        if e == p {
            q = advance(&h, qs, c.flags & U != 0);
            continue;
        }
        out.push(from_units(&h.units[p..qs]));
        out.extend(caps[1..].iter().map(|g| g.map_or(UNIT, |(a, b)| from_units(&h.units[a..b]))));
        p = e;
        q = p;
    }
    out.push(from_units(&h.units[p..n]));
    array(&out)
}
