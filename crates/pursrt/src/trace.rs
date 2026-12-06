//! Runtime flight recorder (`PURSC_TRACE`) backed by the official `dial9` crate (`--features dial9`).
//!
//! In default builds (without `--features dial9`), every hook compiles to a zero-cost no-op.

#[cfg(not(feature = "dial9"))]
mod imp {
    #[inline(always)]
    pub(crate) fn enabled() -> bool { false }
    #[cfg_attr(test, allow(dead_code))]
    #[inline(always)]
    pub(crate) unsafe fn init() {}
    #[inline(always)]
    pub(crate) unsafe fn before_fork() {}
    #[inline(always)]
    pub(crate) unsafe fn after_fork(_worker_idx: u64) {}
    #[inline(always)]
    pub(crate) unsafe fn finish() {}
    #[inline(always)]
    pub(crate) unsafe fn http_start(_req_id: u64, _method: &str, _path: &str, _is_async: bool) {}
    #[inline(always)]
    pub(crate) unsafe fn http_end(_req_id: u64, _status: u16, _dur_ns: u64) {}
    #[inline(always)]
    pub(crate) unsafe fn aff_fiber_run(_fiber_id: u64, _steps: u32, _dur_ns: u64, _end_status: u8) {}
    #[inline(always)]
    pub(crate) unsafe fn alloc_chunk(_bytes: u32, _size_class: u16) {}
    #[inline(always)]
    pub(crate) unsafe fn cycle_collect(_major: bool, _roots: u32, _live: u32, _dur_ns: u64) {}
}

#[cfg(feature = "dial9")]
mod imp {
    use dial9::core::{Encodable, ThreadLocalEncoder, clock_monotonic_ns};
    use dial9::format::{InternedString, TraceEvent};
    use dial9::{Dial9Handle, DiskBuffer, Recorder, recorder};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    static mut ENABLED: bool = false;
    static mut CONFIG: Option<(PathBuf, Option<usize>)> = None;
    static mut ACTIVE: Option<(Recorder, Dial9Handle)> = None;

    struct HttpReqStart<'a> {
        timestamp_ns: u64,
        req_id: u64,
        method: &'a str,
        path: &'a str,
        is_async: u8,
    }

    #[derive(TraceEvent)]
    #[traceevent(wire_slot)]
    struct HttpReqStartWire {
        #[traceevent(timestamp)]
        timestamp_ns: u64,
        req_id: u64,
        method: InternedString,
        path: InternedString,
        is_async: u8,
    }

    impl Encodable for HttpReqStart<'_> {
        fn encode(&self, enc: &mut ThreadLocalEncoder<'_>) {
            let method = enc.intern_string(self.method);
            let path = enc.intern_string(self.path);
            enc.encode(&HttpReqStartWire {
                timestamp_ns: self.timestamp_ns,
                req_id: self.req_id,
                method,
                path,
                is_async: self.is_async,
            });
        }
    }

    #[derive(TraceEvent)]
    #[traceevent(wire_slot)]
    struct HttpReqEnd {
        #[traceevent(timestamp)]
        timestamp_ns: u64,
        req_id: u64,
        status: u16,
        #[traceevent(unit = "ns", kind = "gauge")]
        dur_ns: u64,
    }

    #[derive(TraceEvent)]
    #[traceevent(wire_slot)]
    struct AffFiberRun {
        #[traceevent(timestamp)]
        timestamp_ns: u64,
        fiber_id: u64,
        steps: u32,
        #[traceevent(unit = "ns", kind = "gauge")]
        dur_ns: u64,
        end_status: u8,
    }

    #[derive(TraceEvent)]
    #[traceevent(wire_slot)]
    struct AllocChunk {
        #[traceevent(timestamp)]
        timestamp_ns: u64,
        bytes: u32,
        size_class: u16,
    }

    #[derive(TraceEvent)]
    #[traceevent(wire_slot)]
    struct CycleCollect {
        #[traceevent(timestamp)]
        timestamp_ns: u64,
        major: u8,
        roots: u32,
        live: u32,
        #[traceevent(unit = "ns", kind = "gauge")]
        dur_ns: u64,
    }

    #[inline(always)]
    pub(crate) fn enabled() -> bool { unsafe { ENABLED } }

    fn parse_size(s: &str) -> Option<usize> {
        let s = s.trim().to_ascii_lowercase();
        let (n, shift) = match s.strip_suffix(['k', 'm', 'g']) {
            Some(n) => (n, match s.as_bytes()[s.len() - 1] { b'k' => 10, b'm' => 20, _ => 30 }),
            None => (s.as_str(), 0),
        };
        n.trim().parse::<usize>().ok().and_then(|n| n.checked_shl(shift)).filter(|&n| n >= (64 << 10))
    }

    fn worker_path(base: &Path, pid: u32) -> PathBuf {
        let parent = base.parent().unwrap_or_else(|| Path::new(""));
        match (base.file_stem().and_then(|s| s.to_str()), base.extension().and_then(|e| e.to_str())) {
            (Some(stem), Some(ext)) => parent.join(format!("{stem}.{pid}.{ext}")),
            _ => {
                let name = base.file_name().and_then(|s| s.to_str()).unwrap_or("trace.bin");
                parent.join(format!("{name}.{pid}"))
            }
        }
    }

    unsafe fn start_recorder(out_path: &Path, max_total_size: Option<usize>) {
        if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
        }
        let writer = match max_total_size {
            Some(max) => DiskBuffer::builder().base_path(out_path).max_total_size(max as u64).build(),
            None => DiskBuffer::single_file(out_path),
        };
        match writer {
            Ok(w) => {
                let rec = recorder(w).build();
                let handle = rec.handle().clone();
                ACTIVE = Some((rec, handle));
                ENABLED = true;
            }
            Err(e) => {
                eprintln!("[pursc] warning: cannot open dial9 trace at {}: {e}", out_path.display());
                ACTIVE = None;
                ENABLED = false;
            }
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(crate) unsafe fn init() {
        let Some(path) = std::env::var_os("PURSC_TRACE").filter(|s| !s.is_empty()) else { return };
        let base = PathBuf::from(path);
        let max_total = std::env::var("PURSC_TRACE_MAX_SIZE").ok().and_then(|s| parse_size(&s));
        CONFIG = Some((base.clone(), max_total));
        start_recorder(&base, max_total);
    }

    /// Gracefully stops the active `dial9` recorder before `fork()` so the background flush thread joins cleanly.
    pub(crate) unsafe fn before_fork() {
        ENABLED = false;
        if let Some((rec, handle)) = ACTIVE.take() {
            drop(handle);
            rec.graceful_shutdown(Duration::from_secs(1));
        }
    }

    /// Starts an independent `dial9` recorder in the parent or forked worker process.
    pub(crate) unsafe fn after_fork(worker_idx: u64) {
        let Some((base, max_total)) = CONFIG.as_ref() else { return };
        let out = if worker_idx == 0 { base.clone() } else { worker_path(base, std::process::id()) };
        start_recorder(&out, *max_total);
    }

    pub(crate) unsafe fn finish() {
        ENABLED = false;
        CONFIG = None;
        if let Some((rec, handle)) = ACTIVE.take() {
            drop(handle);
            rec.graceful_shutdown(Duration::from_secs(1));
        }
    }

    pub(crate) unsafe fn http_start(req_id: u64, method: &str, path: &str, is_async: bool) {
        if !ENABLED { return; }
        if let Some((_, h)) = ACTIVE.as_ref() {
            h.record_event(HttpReqStart {
                timestamp_ns: clock_monotonic_ns(),
                req_id,
                method,
                path,
                is_async: u8::from(is_async),
            });
        }
    }

    pub(crate) unsafe fn http_end(req_id: u64, status: u16, dur_ns: u64) {
        if !ENABLED { return; }
        if let Some((_, h)) = ACTIVE.as_ref() {
            h.record_event(HttpReqEnd {
                timestamp_ns: clock_monotonic_ns(),
                req_id,
                status,
                dur_ns,
            });
        }
    }

    pub(crate) unsafe fn aff_fiber_run(fiber_id: u64, steps: u32, dur_ns: u64, end_status: u8) {
        if !ENABLED { return; }
        if let Some((_, h)) = ACTIVE.as_ref() {
            h.record_event(AffFiberRun {
                timestamp_ns: clock_monotonic_ns(),
                fiber_id,
                steps,
                dur_ns,
                end_status,
            });
        }
    }

    pub(crate) unsafe fn alloc_chunk(bytes: u32, size_class: u16) {
        if !ENABLED { return; }
        if let Some((_, h)) = ACTIVE.as_ref() {
            h.record_event(AllocChunk {
                timestamp_ns: clock_monotonic_ns(),
                bytes,
                size_class,
            });
        }
    }

    pub(crate) unsafe fn cycle_collect(major: bool, roots: u32, live: u32, dur_ns: u64) {
        if !ENABLED { return; }
        if let Some((_, h)) = ACTIVE.as_ref() {
            h.record_event(CycleCollect {
                timestamp_ns: clock_monotonic_ns(),
                major: u8::from(major),
                roots,
                live,
                dur_ns,
            });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use dial9::format::Decoder;
        use std::collections::BTreeSet;

        #[test]
        fn dial9_records_and_decodes_all_runtime_events() {
            let _g = crate::TEST_LOCK.lock().unwrap();
            let dir = std::env::temp_dir().join(format!("pursc_dial9_test_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let base = dir.join("trace.bin");

            unsafe {
                CONFIG = Some((base.clone(), None));
                start_recorder(&base, None);
                assert!(enabled());
                http_start(1, "GET", "/work", true);
                alloc_chunk(1 << 20, 2);
                cycle_collect(true, 12, 3, 4500);
                aff_fiber_run(42, 7, 1200, 6);
                http_end(1, 200, 9900);
                finish();
                assert!(!enabled());
            }

            let seg = std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .find(|p| p.extension().is_some_and(|e| e == "bin"))
                .expect("sealed dial9 .bin segment");
            let bytes = std::fs::read(&seg).unwrap();
            let _ = std::fs::remove_dir_all(&dir);

            let mut decoder = Decoder::new(&bytes).expect("valid dial9 trace");
            let mut names = BTreeSet::new();
            decoder
                .for_each_event(|raw| {
                    names.insert(raw.name.to_string());
                })
                .expect("decode dial9 events");
            for expected in ["HttpReqStartWire", "HttpReqEnd", "AffFiberRun", "AllocChunk", "CycleCollect"] {
                assert!(names.contains(expected), "missing {expected} in {names:?}");
            }
        }
    }
}

pub(crate) use imp::*;
