//! Node's `EventEmitter` and its file streams. An emitter is a cell `[listeners][kind][path][fd]`: `listeners` is a
//! flat array of `name, callback` pairs, replaced on every subscription so the reference count stays exact; `kind` is
//! 0 for a plain emitter, 1 for a read stream and 2 for a write stream, whose `path` and open `fd` follow. A stream is
//! what `Node.EventEmitter` sees, because `Node.Stream.toEventEmitter` coerces one to the other.
use super::*;
use crate::buffer::int_of;
use std::os::unix::io::FromRawFd;

unsafe fn field(v: u64, i: usize) -> u64 { *(v as *const u64).add(1 + i) }

unsafe fn put(v: u64, i: usize, x: u64) {
    let p = (v as *mut u64).add(1 + i);
    let old = *p;
    *p = x;
    dec(old);
}

pub(crate) unsafe fn stream(kind: i64, path: &[u8], fd: i64) -> u64 {
    let p = rt_alloc(EMIT, 4);
    let l = rt_alloc(ARR, 1);
    *l.add(1) = 0;
    *p.add(1) = l as u64;
    *p.add(2) = imm(kind);
    *p.add(3) = new_str(&[path]);
    *p.add(4) = imm(fd);
    p as u64
}

unsafe fn listeners(e: u64) -> *mut u64 { field(e, 0) as *mut u64 }

/// Calls every listener of `name`. A stream's own events (`end`, `finish`, `close`) carry no argument, so a listener
/// is the `Effect Unit` that `Node.Stream`'s event handles pass.
pub(crate) unsafe fn emit(e: u64, name: &[u8]) {
    let l = listeners(e);
    let n = *l.add(1) as usize;
    let cbs: Vec<Own> = (0..n).step_by(2).filter(|&i| &utf8(*l.add(2 + i))[..] == name).map(|i| Own::share(*l.add(3 + i))).collect();
    for cb in cbs {
        dec(rt_apply(cb.into_raw(), UNIT));
    }
}

crate::effect_fn!(rt_ee_on, ee_on_code(e, name, cb) {
    let old = listeners(e);
    let n = *old.add(1) as usize;
    let l = rt_alloc(ARR, 1 + n as u64 + 2);
    *l.add(1) = (n + 2) as u64;
    for i in 0..n {
        let v = *old.add(2 + i);
        inc(v);
        *l.add(2 + i) = v;
    }
    inc(name);
    *l.add(2 + n) = name;
    inc(cb);
    *l.add(3 + n) = cb;
    put(e, 0, l as u64);
    UNIT
});

crate::effect_fn!(rt_ee_off, ee_off_code(e, name, cb) {
    let old = listeners(e);
    let n = *old.add(1) as usize;
    let want = utf8(name);
    let at = (0..n).step_by(2).filter(|&i| &utf8(*old.add(2 + i))[..] == &*want && *old.add(3 + i) == cb).next_back();
    match at {
        None => UNIT,
        Some(at) => {
            let l = rt_alloc(ARR, 1 + n as u64 - 2);
            *l.add(1) = (n - 2) as u64;
            let mut j = 0;
            for i in 0..n {
                if i == at || i == at + 1 { continue }
                let v = *old.add(2 + i);
                inc(v);
                *l.add(2 + j) = v;
                j += 1;
            }
            put(e, 0, l as u64);
            UNIT
        }
    }
});

crate::effect_fn!(rt_ee_new, ee_new_code() { stream(0, b"", -1) });

crate::effect_fn!(rt_stream_pipe, stream_pipe_code(r, w) {
    let (r, w) = (Own::share(r), Own::share(w));
    spawn(async move {
        let rf = int_of(field(r.raw(), 3)) as i32;
        let wf = int_of(field(w.raw(), 3)) as i32;
        if rf < 0 || wf < 0 { return }
        put(r.raw(), 3, imm(-1));
        put(w.raw(), 3, imm(-1));
        let res = tokio::task::spawn_blocking(move || {
            let mut src = std::fs::File::from_raw_fd(rf);
            let mut dst = std::fs::File::from_raw_fd(wf);
            std::io::copy(&mut src, &mut dst)
        }).await;
        match res {
            Ok(Ok(_)) => {
                emit(w.raw(), b"finish");
                emit(r.raw(), b"end");
            }
            Ok(Err(e)) => eprintln!("[pursc] pipe error: {e}"),
            Err(e) => eprintln!("[pursc] pipe task failed: {e}"),
        }
    });
    UNIT
});
