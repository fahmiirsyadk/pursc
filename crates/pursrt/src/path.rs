//! Node's `path` module on POSIX, ported from Node's lib/path.js so that results match byte for byte.
//! Positions are byte offsets. Separators and dots are ASCII, so every slice lands on a character boundary.

pub fn normalize(p: &[u8]) -> Vec<u8> {
    if p.is_empty() { return b".".to_vec() }
    let abs = p[0] == b'/';
    let trailing = p[p.len() - 1] == b'/';
    let mut out = normalize_string(p, !abs);
    if out.is_empty() { return if abs { b"/".to_vec() } else if trailing { b"./".to_vec() } else { b".".to_vec() } }
    if trailing { out.push(b'/') }
    if abs { [b"/".as_slice(), out.as_slice()].concat() } else { out }
}

fn normalize_string(path: &[u8], allow_above_root: bool) -> Vec<u8> {
    let mut res: Vec<u8> = vec![];
    let mut last_segment_len: isize = 0;
    let mut last_slash: isize = -1;
    let mut dots: isize = 0;
    let mut code = 0u8;
    for i in 0..=path.len() {
        if i < path.len() {
            code = path[i]
        } else if code == b'/' {
            break;
        } else {
            code = b'/'
        }
        let at = i as isize;
        if code != b'/' {
            if code == b'.' && dots != -1 { dots += 1 } else { dots = -1 }
            continue;
        }
        if last_slash != at - 1 && dots != 1 {
            if dots == 2 {
                let ends_dotdot = last_segment_len == 2 && res.ends_with(b"..");
                if !ends_dotdot {
                    if res.len() > 2 {
                        match res.iter().rposition(|&c| c == b'/') {
                            None => {
                                res.clear();
                                last_segment_len = 0;
                            }
                            Some(k) => {
                                res.truncate(k);
                                last_segment_len = res.len() as isize - 1 - res.iter().rposition(|&c| c == b'/').map_or(-1, |j| j as isize);
                            }
                        }
                        last_slash = at;
                        dots = 0;
                        continue;
                    }
                    if !res.is_empty() {
                        res.clear();
                        last_segment_len = 0;
                        last_slash = at;
                        dots = 0;
                        continue;
                    }
                }
                if allow_above_root {
                    if res.is_empty() { res.extend(b"..") } else { res.extend(b"/..") }
                    last_segment_len = 2;
                }
            } else {
                let segment = &path[(last_slash + 1) as usize..i];
                if res.is_empty() {
                    res = segment.to_vec()
                } else {
                    res.push(b'/');
                    res.extend(segment);
                }
                last_segment_len = at - last_slash - 1;
            }
        }
        last_slash = at;
        dots = 0;
    }
    res
}

pub fn join(segments: &[&[u8]]) -> Vec<u8> {
    let mut joined: Option<Vec<u8>> = None;
    for s in segments.iter().filter(|s| !s.is_empty()) {
        match &mut joined {
            None => joined = Some(s.to_vec()),
            Some(j) => {
                j.push(b'/');
                j.extend(*s);
            }
        }
    }
    joined.map_or_else(|| b".".to_vec(), |j| normalize(&j))
}

pub fn resolve(segments: &[&[u8]], cwd: &[u8]) -> Vec<u8> {
    let mut resolved: Vec<u8> = vec![];
    let mut absolute = false;
    let mut i = segments.len() as isize - 1;
    while i >= -1 && !absolute {
        let p = if i >= 0 { segments[i as usize] } else { cwd };
        i -= 1;
        if p.is_empty() { continue }
        resolved = [p, b"/".as_slice(), resolved.as_slice()].concat();
        absolute = p[0] == b'/';
    }
    let n = normalize_string(&resolved, !absolute);
    if absolute {
        [b"/".as_slice(), n.as_slice()].concat()
    } else if n.is_empty() {
        b".".to_vec()
    } else {
        n
    }
}

pub fn relative(from: &[u8], to: &[u8], cwd: &[u8]) -> Vec<u8> {
    if from == to { return vec![] }
    let from = resolve(&[from], cwd);
    let to = resolve(&[to], cwd);
    if from == to { return vec![] }
    let (from_len, to_len) = (from.len() - 1, to.len() - 1);
    let length = from_len.min(to_len);
    let mut last_common_sep: isize = -1;
    let mut i = 0;
    while i < length {
        let c = from[1 + i];
        if c != to[1 + i] { break }
        if c == b'/' { last_common_sep = i as isize }
        i += 1;
    }
    if i == length {
        if to_len > length {
            if to[1 + i] == b'/' { return to[2 + i..].to_vec() }
            if i == 0 { return to[1 + i..].to_vec() }
        } else if from_len > length {
            if from[1 + i] == b'/' {
                last_common_sep = i as isize
            } else if i == 0 {
                last_common_sep = 0
            }
        }
    }
    let mut out: Vec<u8> = vec![];
    for k in (2 + last_common_sep) as usize..=from.len() {
        if k == from.len() || from[k] == b'/' {
            out.extend(if out.is_empty() { &b".."[..] } else { &b"/.."[..] })
        }
    }
    out.extend(&to[(1 + last_common_sep) as usize..]);
    out
}

pub fn dirname(p: &[u8]) -> Vec<u8> {
    if p.is_empty() { return b".".to_vec() }
    let has_root = p[0] == b'/';
    let mut end: isize = -1;
    let mut matched_slash = true;
    for i in (1..p.len()).rev() {
        if p[i] != b'/' {
            matched_slash = false
        } else if !matched_slash {
            end = i as isize;
            break;
        }
    }
    if end == -1 { return if has_root { b"/".to_vec() } else { b".".to_vec() } }
    if has_root && end == 1 { return b"//".to_vec() }
    p[..end as usize].to_vec()
}

pub fn basename(p: &[u8], suffix: Option<&[u8]>) -> Vec<u8> {
    let mut start = 0usize;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    if let Some(suffix) = suffix.filter(|s| !s.is_empty() && s.len() <= p.len()) {
        if suffix == p { return vec![] }
        let mut ext_idx: isize = suffix.len() as isize - 1;
        let mut first_non_slash_end: Option<usize> = None;
        for i in (0..p.len()).rev() {
            let code = p[i];
            if code == b'/' {
                if !matched_slash {
                    start = i + 1;
                    break;
                }
                continue;
            }
            if first_non_slash_end.is_none() {
                matched_slash = false;
                first_non_slash_end = Some(i + 1);
            }
            if ext_idx >= 0 {
                if code == suffix[ext_idx as usize] {
                    ext_idx -= 1;
                    if ext_idx == -1 { end = Some(i) }
                } else {
                    ext_idx = -1;
                    end = first_non_slash_end;
                }
            }
        }
        let end = if end == Some(start) { first_non_slash_end } else { Some(end.unwrap_or(p.len())) };
        return p[start..end.unwrap_or(p.len())].to_vec();
    }
    for i in (0..p.len()).rev() {
        if p[i] != b'/' && end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        } else if p[i] == b'/' && !matched_slash {
            start = i + 1;
            break;
        }
    }
    end.map_or(vec![], |e| p[start..e].to_vec())
}

/// Node's scan of the last path segment, from the end down to `lo`: where its last dot is, where the segment
/// starts, where the name ends, and the state that decides whether the dot starts an extension.
struct Name { dot: isize, part: usize, end: isize, state: i8 }

fn scan(p: &[u8], lo: usize) -> Name {
    let (mut dot, mut part, mut end, mut state) = (-1isize, 0usize, -1isize, 0i8);
    let mut matched_slash = true;
    for i in (lo..p.len()).rev() {
        let code = p[i];
        if code == b'/' {
            if !matched_slash {
                part = i + 1;
                break;
            }
            continue;
        }
        if end == -1 {
            matched_slash = false;
            end = i as isize + 1;
        }
        if code == b'.' {
            if dot == -1 { dot = i as isize } else if state != 1 { state = 1 }
        } else if dot != -1 {
            state = -1;
        }
    }
    Name { dot, part, end, state }
}

impl Name {
    fn has_ext(&self) -> bool {
        self.dot != -1 && self.state != 0 && !(self.state == 1 && self.dot == self.end - 1 && self.dot == self.part as isize + 1)
    }
}

pub fn extname(p: &[u8]) -> Vec<u8> {
    let n = scan(p, 0);
    if n.end == -1 || !n.has_ext() { vec![] } else { p[n.dot as usize..n.end as usize].to_vec() }
}

/// Node's `parse`: root, dir, base, ext and name, in that order.
pub fn parse(p: &[u8]) -> [Vec<u8>; 5] {
    let mut r: [Vec<u8>; 5] = Default::default();
    if p.is_empty() { return r }
    let abs = p[0] == b'/';
    if abs { r[0] = b"/".to_vec() }
    let n = scan(p, usize::from(abs));
    if n.end != -1 {
        let start = if n.part == 0 && abs { 1 } else { n.part };
        let end = n.end as usize;
        if n.has_ext() {
            r[4] = p[start..n.dot as usize].to_vec();
            r[2] = p[start..end].to_vec();
            r[3] = p[n.dot as usize..end].to_vec();
        } else {
            r[2] = p[start..end].to_vec();
            r[4] = r[2].clone();
        }
    }
    if n.part > 0 {
        r[1] = p[..n.part - 1].to_vec()
    } else if abs {
        r[1] = b"/".to_vec()
    }
    r
}

pub fn is_absolute(p: &[u8]) -> bool { p.first() == Some(&b'/') }
