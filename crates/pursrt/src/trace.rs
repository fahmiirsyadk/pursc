//! Dial9-style compact binary flight recorder for `pursrt` and `pursrt-ext` (`PURSC_TRACE`).
//!
//! When `PURSC_TRACE` is unset, `enabled()` is a single static bool load (`false`) with zero
//! allocations, no file descriptors, and no clock reads. When set to a file path, events are
//! encoded directly into a pre-allocated buffer (or a bounded ring buffer with `PURSC_TRACE_RING=1`)
//! using a self-describing schema + interned-string binary format (`.p9t`).
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"P9TR";
const VERSION: u16 = 1;

const TAG_SCHEMA: u8 = 0x01;
const TAG_STR: u8 = 0x02;
const TAG_EVT: u8 = 0x03;
const TAG_TS_RESET: u8 = 0x04;

const FT_U8: u8 = 1;
const FT_U16: u8 = 2;
const FT_U32: u8 = 3;
const FT_U64: u8 = 4;
const FT_STR: u8 = 5;

const SCH_HTTP_START: u8 = 1;
const SCH_HTTP_END: u8 = 2;
const SCH_AFF_RUN: u8 = 3;
const SCH_ALLOC_CHUNK: u8 = 4;
const SCH_CYCLE_COLLECT: u8 = 5;

#[cfg_attr(test, allow(dead_code))]
const DEFAULT_BUF: usize = 1 << 20;
const MIN_BUF: usize = 16 << 10;

static mut ENABLED: bool = false;
static mut STATE: Option<TraceState> = None;

struct TraceState {
    base_path: PathBuf,
    out_path: PathBuf,
    ring: bool,
    buf_cap: usize,
    chunk_cap: usize,
    max_chunks: usize,
    start_inst: Instant,
    file: Option<File>,
    meta_buf: Vec<u8>,
    buf: Vec<u8>,
    chunks: VecDeque<Vec<u8>>,
    strings: HashMap<String, u32>,
    next_str_id: u32,
    last_ns: u64,
    has_ts: bool,
}

#[inline(always)]
pub(crate) fn enabled() -> bool { unsafe { ENABLED } }

fn parse_buf_size(s: &str) -> Option<usize> {
    let s = s.trim().to_ascii_lowercase();
    let (n, shift) = match s.strip_suffix(['k', 'm']) {
        Some(n) => (n, if s.ends_with('k') { 10 } else { 20 }),
        None => (s.as_str(), 0),
    };
    n.trim().parse::<usize>().ok().and_then(|n| n.checked_shl(shift)).map(|n| n.max(MIN_BUF))
}

fn worker_path(base: &Path, pid: u32) -> PathBuf {
    let parent = base.parent().unwrap_or_else(|| Path::new(""));
    match (base.file_stem().and_then(|s| s.to_str()), base.extension().and_then(|e| e.to_str())) {
        (Some(stem), Some(ext)) => parent.join(format!("{stem}.{pid}.{ext}")),
        _ => {
            let name = base.file_name().and_then(|s| s.to_str()).unwrap_or("trace.p9t");
            parent.join(format!("{name}.{pid}"))
        }
    }
}

fn write_header(dst: &mut Vec<u8>, pid: u32, start_unix_ns: u64, start_mono_ns: u64) {
    dst.extend_from_slice(MAGIC);
    dst.extend_from_slice(&VERSION.to_le_bytes());
    dst.extend_from_slice(&pid.to_le_bytes());
    dst.extend_from_slice(&start_unix_ns.to_le_bytes());
    dst.extend_from_slice(&start_mono_ns.to_le_bytes());
}

fn write_schema(dst: &mut Vec<u8>, id: u8, name: &str, fields: &[(&str, u8)]) {
    let nb = name.as_bytes();
    let nlen = nb.len().min(u8::MAX as usize);
    dst.push(TAG_SCHEMA);
    dst.push(id);
    dst.push(nlen as u8);
    dst.extend_from_slice(&nb[..nlen]);
    let nf = fields.len().min(u8::MAX as usize);
    dst.push(nf as u8);
    for &(fname, ftype) in &fields[..nf] {
        let fb = fname.as_bytes();
        let flen = fb.len().min(u8::MAX as usize);
        dst.push(flen as u8);
        dst.extend_from_slice(&fb[..flen]);
        dst.push(ftype);
    }
}

fn write_builtin_schemas(dst: &mut Vec<u8>) {
    write_schema(
        dst,
        SCH_HTTP_START,
        "HttpReqStart",
        &[("req_id", FT_U64), ("method", FT_STR), ("path", FT_STR), ("is_async", FT_U8)],
    );
    write_schema(
        dst,
        SCH_HTTP_END,
        "HttpReqEnd",
        &[("req_id", FT_U64), ("status", FT_U16), ("dur_ns", FT_U64)],
    );
    write_schema(
        dst,
        SCH_AFF_RUN,
        "AffFiberRun",
        &[("fiber_id", FT_U64), ("steps", FT_U32), ("dur_ns", FT_U64), ("end_status", FT_U8)],
    );
    write_schema(
        dst,
        SCH_ALLOC_CHUNK,
        "AllocChunk",
        &[("bytes", FT_U32), ("size_class", FT_U16)],
    );
    write_schema(
        dst,
        SCH_CYCLE_COLLECT,
        "CycleCollect",
        &[("major", FT_U8), ("roots", FT_U32), ("live", FT_U32), ("dur_ns", FT_U64)],
    );
}

impl TraceState {
    fn new(base_path: PathBuf, out_path: PathBuf, ring: bool, buf_cap: usize, start_inst: Instant) -> Option<Self> {
        let buf_cap = buf_cap.max(MIN_BUF);
        let chunk_cap = (buf_cap / 4).clamp(4 << 10, 64 << 10);
        let max_chunks = (buf_cap / chunk_cap).max(1);
        let file = if ring {
            None
        } else {
            match File::create(&out_path) {
                Ok(f) => Some(f),
                Err(e) => {
                    eprintln!("[pursc] warning: cannot open trace file {}: {e}", out_path.display());
                    return None;
                }
            }
        };
        let pid = std::process::id();
        let unix_ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        let mono_ns = start_inst.elapsed().as_nanos() as u64;
        let mut s = TraceState {
            base_path,
            out_path,
            ring,
            buf_cap,
            chunk_cap,
            max_chunks,
            start_inst,
            file,
            meta_buf: Vec::with_capacity(4096),
            buf: Vec::with_capacity(if ring { chunk_cap } else { buf_cap }),
            chunks: VecDeque::with_capacity(max_chunks),
            strings: HashMap::new(),
            next_str_id: 1,
            last_ns: mono_ns,
            has_ts: false,
        };
        if ring {
            write_header(&mut s.meta_buf, pid, unix_ns, mono_ns);
            write_builtin_schemas(&mut s.meta_buf);
        } else {
            write_header(&mut s.buf, pid, unix_ns, mono_ns);
            write_builtin_schemas(&mut s.buf);
            s.has_ts = true;
        }
        Some(s)
    }

    fn now_ns(&self) -> u64 { self.start_inst.elapsed().as_nanos() as u64 }

    fn flush_stream(&mut self) {
        if self.buf.is_empty() { return; }
        if let Some(f) = self.file.as_mut() {
            let _ = f.write_all(&self.buf);
        }
        self.buf.clear();
    }

    fn rotate_ring_chunk(&mut self) {
        if self.buf.is_empty() { return; }
        let old = std::mem::replace(&mut self.buf, Vec::with_capacity(self.chunk_cap));
        if self.chunks.len() + 1 >= self.max_chunks {
            let _ = self.chunks.pop_front();
        }
        self.chunks.push_back(old);
        self.has_ts = false;
    }

    fn flush_if_needed(&mut self, incoming: usize) {
        if self.ring {
            if !self.buf.is_empty() && self.buf.len() + incoming > self.chunk_cap {
                self.rotate_ring_chunk();
            }
        } else if self.buf.len() + incoming > self.buf_cap {
            self.flush_stream();
        }
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.strings.get(s) {
            return id;
        }
        let id = self.next_str_id;
        self.next_str_id += 1;
        self.strings.insert(s.to_owned(), id);
        let b = s.as_bytes();
        let len = b.len().min(u16::MAX as usize);
        if self.ring {
            self.meta_buf.push(TAG_STR);
            self.meta_buf.extend_from_slice(&id.to_le_bytes());
            self.meta_buf.extend_from_slice(&(len as u16).to_le_bytes());
            self.meta_buf.extend_from_slice(&b[..len]);
        } else {
            self.flush_if_needed(7 + len);
            self.buf.push(TAG_STR);
            self.buf.extend_from_slice(&id.to_le_bytes());
            self.buf.extend_from_slice(&(len as u16).to_le_bytes());
            self.buf.extend_from_slice(&b[..len]);
        }
        id
    }

    fn begin_event(&mut self, schema_id: u8, payload_len: usize) {
        let now = self.now_ns();
        let dt = now.saturating_sub(self.last_ns);
        let need_reset = !self.has_ts || dt >= (1u64 << 24);
        let needed = (if need_reset { 9 } else { 0 }) + 5 + payload_len;
        self.flush_if_needed(needed);
        let now = self.now_ns();
        let dt = now.saturating_sub(self.last_ns);
        if !self.has_ts || dt >= (1u64 << 24) {
            self.buf.push(TAG_TS_RESET);
            self.buf.extend_from_slice(&now.to_le_bytes());
            self.last_ns = now;
            self.has_ts = true;
        }
        let delta = now.saturating_sub(self.last_ns).min((1 << 24) - 1) as u32;
        self.last_ns = now;
        let db = delta.to_le_bytes();
        self.buf.push(TAG_EVT);
        self.buf.push(schema_id);
        self.buf.extend_from_slice(&db[..3]);
    }

    fn finish_and_write(&mut self) {
        if self.ring {
            match File::create(&self.out_path) {
                Ok(mut f) => {
                    let _ = f.write_all(&self.meta_buf);
                    for c in &self.chunks {
                        let _ = f.write_all(c);
                    }
                    let _ = f.write_all(&self.buf);
                    let _ = f.flush();
                }
                Err(e) => {
                    eprintln!("[pursc] warning: cannot write trace file {}: {e}", self.out_path.display());
                }
            }
            self.chunks.clear();
            self.buf.clear();
        } else {
            self.flush_stream();
            if let Some(f) = self.file.as_mut() {
                let _ = f.flush();
            }
        }
    }
}

#[cfg_attr(test, allow(dead_code))]
pub(crate) unsafe fn init() {
    let Some(path) = std::env::var_os("PURSC_TRACE").filter(|s| !s.is_empty()) else { return };
    let base = PathBuf::from(path);
    let ring = std::env::var_os("PURSC_TRACE_RING").is_some_and(|v| v == "1");
    let buf_cap = std::env::var("PURSC_TRACE_BUF").ok().and_then(|s| parse_buf_size(&s)).unwrap_or(DEFAULT_BUF);
    init_with(base.clone(), base, ring, buf_cap, Instant::now());
}

unsafe fn init_with(base_path: PathBuf, out_path: PathBuf, ring: bool, buf_cap: usize, start_inst: Instant) {
    if let Some(st) = TraceState::new(base_path, out_path, ring, buf_cap, start_inst) {
        STATE = Some(st);
        ENABLED = true;
    } else {
        STATE = None;
        ENABLED = false;
    }
}

/// Switches a forked child process onto its own per-PID trace file without flushing the parent's stream.
pub(crate) unsafe fn on_fork() {
    if !ENABLED { return; }
    let Some(prev) = STATE.take() else { ENABLED = false; return; };
    let base = prev.base_path.clone();
    let ring = prev.ring;
    let buf_cap = prev.buf_cap;
    let start_inst = prev.start_inst;
    drop(prev); // drops inherited fd without flushing parent's pending buffer
    let out = worker_path(&base, std::process::id());
    init_with(base, out, ring, buf_cap, start_inst);
}

pub(crate) unsafe fn finish() {
    if !ENABLED { return; }
    ENABLED = false;
    if let Some(mut st) = STATE.take() {
        st.finish_and_write();
    }
}

pub(crate) unsafe fn http_start(req_id: u64, method: &str, path: &str, is_async: bool) {
    if !ENABLED { return; }
    if let Some(st) = STATE.as_mut() {
        let m_id = st.intern(method);
        let p_id = st.intern(path);
        st.begin_event(SCH_HTTP_START, 17);
        st.buf.extend_from_slice(&req_id.to_le_bytes());
        st.buf.extend_from_slice(&m_id.to_le_bytes());
        st.buf.extend_from_slice(&p_id.to_le_bytes());
        st.buf.push(u8::from(is_async));
    }
}

pub(crate) unsafe fn http_end(req_id: u64, status: u16, dur_ns: u64) {
    if !ENABLED { return; }
    if let Some(st) = STATE.as_mut() {
        st.begin_event(SCH_HTTP_END, 18);
        st.buf.extend_from_slice(&req_id.to_le_bytes());
        st.buf.extend_from_slice(&status.to_le_bytes());
        st.buf.extend_from_slice(&dur_ns.to_le_bytes());
    }
}

pub(crate) unsafe fn aff_fiber_run(fiber_id: u64, steps: u32, dur_ns: u64, end_status: u8) {
    if !ENABLED { return; }
    if let Some(st) = STATE.as_mut() {
        st.begin_event(SCH_AFF_RUN, 21);
        st.buf.extend_from_slice(&fiber_id.to_le_bytes());
        st.buf.extend_from_slice(&steps.to_le_bytes());
        st.buf.extend_from_slice(&dur_ns.to_le_bytes());
        st.buf.push(end_status);
    }
}

pub(crate) unsafe fn alloc_chunk(bytes: u32, size_class: u16) {
    if !ENABLED { return; }
    if let Some(st) = STATE.as_mut() {
        st.begin_event(SCH_ALLOC_CHUNK, 6);
        st.buf.extend_from_slice(&bytes.to_le_bytes());
        st.buf.extend_from_slice(&size_class.to_le_bytes());
    }
}

pub(crate) unsafe fn cycle_collect(major: bool, roots: u32, live: u32, dur_ns: u64) {
    if !ENABLED { return; }
    if let Some(st) = STATE.as_mut() {
        st.begin_event(SCH_CYCLE_COLLECT, 17);
        st.buf.push(u8::from(major));
        st.buf.extend_from_slice(&roots.to_le_bytes());
        st.buf.extend_from_slice(&live.to_le_bytes());
        st.buf.extend_from_slice(&dur_ns.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_counts(data: &[u8]) -> (Vec<(u8, String)>, HashMap<u32, String>, Vec<(u8, u64)>) {
        assert_eq!(&data[..4], MAGIC);
        assert_eq!(u16::from_le_bytes(data[4..6].try_into().unwrap()), VERSION);
        let _pid = u32::from_le_bytes(data[6..10].try_into().unwrap());
        let _unix_ns = u64::from_le_bytes(data[10..18].try_into().unwrap());
        let mut cur_ts = u64::from_le_bytes(data[18..26].try_into().unwrap());

        let mut i = 26;
        let mut schemas: HashMap<u8, (String, Vec<u8>)> = HashMap::new();
        let mut strings: HashMap<u32, String> = HashMap::new();
        let mut events = Vec::new();
        while i < data.len() {
            let tag = data[i];
            i += 1;
            match tag {
                TAG_SCHEMA => {
                    let id = data[i];
                    let nlen = data[i + 1] as usize;
                    i += 2;
                    let name = std::str::from_utf8(&data[i..i + nlen]).unwrap().to_string();
                    i += nlen;
                    let nf = data[i] as usize;
                    i += 1;
                    let mut ftypes = Vec::with_capacity(nf);
                    for _ in 0..nf {
                        let flen = data[i] as usize;
                        i += 1 + flen;
                        ftypes.push(data[i]);
                        i += 1;
                    }
                    schemas.insert(id, (name, ftypes));
                }
                TAG_STR => {
                    let sid = u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
                    let slen = u16::from_le_bytes(data[i + 4..i + 6].try_into().unwrap()) as usize;
                    i += 6;
                    let s = std::str::from_utf8(&data[i..i + slen]).unwrap().to_string();
                    i += slen;
                    strings.insert(sid, s);
                }
                TAG_TS_RESET => {
                    cur_ts = u64::from_le_bytes(data[i..i + 8].try_into().unwrap());
                    i += 8;
                }
                TAG_EVT => {
                    let sid = data[i];
                    let delta = (data[i + 1] as u64) | ((data[i + 2] as u64) << 8) | ((data[i + 3] as u64) << 16);
                    cur_ts += delta;
                    i += 4;
                    let (_, ftypes) = &schemas[&sid];
                    for &ft in ftypes {
                        i += match ft {
                            FT_U8 => 1,
                            FT_U16 => 2,
                            FT_U32 | FT_STR => 4,
                            FT_U64 => 8,
                            _ => panic!("unknown field type {ft}"),
                        };
                    }
                    events.push((sid, cur_ts));
                }
                other => panic!("unexpected record tag {other:#x}"),
            }
        }
        let mut sch_list: Vec<_> = schemas.into_iter().map(|(id, (n, _))| (id, n)).collect();
        sch_list.sort();
        (sch_list, strings, events)
    }

    #[test]
    fn parses_buf_size_and_worker_paths() {
        assert_eq!(parse_buf_size("64k"), Some(64 << 10));
        assert_eq!(parse_buf_size("2m"), Some(2 << 20));
        assert_eq!(parse_buf_size("1024"), Some(MIN_BUF));
        assert_eq!(worker_path(Path::new("/tmp/app.p9t"), 42), PathBuf::from("/tmp/app.42.p9t"));
        assert_eq!(worker_path(Path::new("/tmp/trace"), 7), PathBuf::from("/tmp/trace.7"));
    }

    #[test]
    fn encodes_streaming_trace_with_interning_and_resets() {
        let _g = crate::TEST_LOCK.lock().unwrap();
        let path = std::env::temp_dir().join(format!("pursc_test_stream_{}.p9t", std::process::id()));
        let _ = std::fs::remove_file(&path);
        unsafe {
            init_with(path.clone(), path.clone(), false, MIN_BUF, Instant::now());
            assert!(enabled());
            http_start(1, "GET", "/hello", false);
            http_end(1, 200, 12345);
            http_start(2, "GET", "/hello", true);
            // Force a synthetic TS_RESET (> 24 bits elapsed since last_ns)
            STATE.as_mut().unwrap().last_ns = 0;
            std::thread::sleep(std::time::Duration::from_millis(18));
            alloc_chunk(1 << 20, 2);
            cycle_collect(true, 10, 4, 5000);
            aff_fiber_run(99, 7, 3000, 6);
            finish();
            assert!(!enabled());
        }
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let (schemas, strings, events) = decode_counts(&bytes);
        assert_eq!(schemas.len(), 5);
        // "GET" and "/hello" were each interned only once despite two HttpReqStart calls
        assert_eq!(strings.len(), 2);
        assert_eq!(events.len(), 6);
        for w in events.windows(2) {
            assert!(w[1].1 >= w[0].1);
        }
    }

    #[test]
    fn ring_mode_sheds_old_chunks_while_keeping_valid_stream() {
        let _g = crate::TEST_LOCK.lock().unwrap();
        let path = std::env::temp_dir().join(format!("pursc_test_ring_{}.p9t", std::process::id()));
        let _ = std::fs::remove_file(&path);
        unsafe {
            init_with(path.clone(), path.clone(), true, MIN_BUF, Instant::now());
            for i in 0..3000u64 {
                http_start(i, "POST", "/work", false);
                http_end(i, 200, 100);
            }
            finish();
        }
        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(bytes.len() <= MIN_BUF + 4096, "ring output grew unbounded: {}", bytes.len());
        let (schemas, strings, events) = decode_counts(&bytes);
        assert_eq!(schemas.len(), 5);
        assert_eq!(strings.len(), 2);
        assert!(events.len() < 6000 && !events.is_empty());
    }
}
