//! Node's `EventEmitter` and file/pipe streams. An emitter cell holds `[listeners][kind][path][fd]`:
//! `listeners` is a flat array of `(name, callback, once_bool)` triples so iteration and removal keep
//! exact reference counts; `kind` is 0 for emitter, 1 for read file stream, 2 for write file stream,
//! 3 for ChildProcess, and 4 for pipe stream. `process.stdin` is a read file stream on fd 0, and `process.stdout` and
//! `process.stderr` are write file streams on fds 1 and 2, which are never closed.
use super::*;
use crate::buffer::{data, encode, encoding, int_of};
use std::collections::BTreeMap;
use std::os::unix::io::FromRawFd;
use tokio::sync::mpsc::UnboundedSender;

unsafe fn field(v: u64, i: usize) -> u64 { *(v as *const u64).add(1 + i) }

unsafe fn put(v: u64, i: usize, x: u64) {
    let p = (v as *mut u64).add(1 + i);
    let old = *p;
    *p = x;
    dec(old);
}

pub(crate) unsafe fn stream_id(e: u64) -> i64 { int_of(field(e, 3)) }

/// The kind of a Node.Net socket: its `close` comes from its reader, after its `end`.
pub(crate) const SOCKET: i64 = 6;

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

static mut PIPE_WRITERS: BTreeMap<i64, UnboundedSender<Option<Vec<u8>>>> = BTreeMap::new();
static mut NEXT_PIPE_ID: i64 = 1000;

pub(crate) unsafe fn next_stream_id() -> i64 {
    NEXT_PIPE_ID += 1;
    NEXT_PIPE_ID
}

pub(crate) unsafe fn register_pipe_writer(tx: UnboundedSender<Option<Vec<u8>>>) -> i64 {
    let id = next_stream_id();
    PIPE_WRITERS.insert(id, tx);
    id
}

pub(crate) unsafe fn close_pipe_writer(id: i64) {
    if let Some(tx) = PIPE_WRITERS.remove(&id) {
        let _ = tx.send(None);
    }
}

/// Calls every listener of `name` with `args`, removing matching `once` listeners before invocation.
pub(crate) unsafe fn emit_args(e: u64, name: &[u8], args: &[u64]) {
    let old = listeners(e);
    let n = *old.add(1) as usize;
    let mut cbs = Vec::new();
    let mut keep = Vec::new();
    for i in (0..n).step_by(3) {
        let k = *old.add(2 + i);
        let cb = *old.add(3 + i);
        let once = *old.add(4 + i);
        if &utf8(k)[..] == name {
            cbs.push(Own::share(cb));
            if once == TRUE {
                continue;
            }
        }
        keep.push((k, cb, once));
    }
    if keep.len() * 3 != n {
        let l = rt_alloc(ARR, 1 + (keep.len() * 3) as u64);
        *l.add(1) = (keep.len() * 3) as u64;
        for (j, (k, cb, once)) in keep.into_iter().enumerate() {
            inc(k);
            inc(cb);
            *l.add(2 + 3 * j) = k;
            *l.add(3 + 3 * j) = cb;
            *l.add(4 + 3 * j) = once;
        }
        put(e, 0, l as u64);
    }
    for cb in cbs {
        let mut v = cb.into_raw();
        for &a in args {
            inc(a);
            v = rt_apply(v, a);
        }
        dec(rt_apply(v, UNIT));
    }
}

pub(crate) unsafe fn emit(e: u64, name: &[u8]) { emit_args(e, name, &[]) }

/// Adds `cb` (borrowed) as a listener of `name` (borrowed).
pub(crate) unsafe fn add_listener(e: u64, name: u64, cb: u64, prepend: bool, once: bool) {
    let old = listeners(e);
    let n = *old.add(1) as usize;
    let l = rt_alloc(ARR, 1 + n as u64 + 3);
    *l.add(1) = (n + 3) as u64;
    let copy_range = |dst_off: usize| {
        for i in 0..n {
            let v = *old.add(2 + i);
            inc(v);
            *l.add(2 + dst_off + i) = v;
        }
    };
    let pos = if prepend {
        copy_range(3);
        0
    } else {
        copy_range(0);
        n
    };
    inc(name);
    inc(cb);
    *l.add(2 + pos) = name;
    *l.add(3 + pos) = cb;
    *l.add(4 + pos) = if once { TRUE } else { FALSE };
    put(e, 0, l as u64);
    rt_cycle_store(e, cb);
    if &utf8(name)[..] == b"data" && int_of(field(e, 1)) == READ_FILE { flow(e) }
}

/// The kind of a stream that `createReadStream` opened.
pub(crate) const READ_FILE: i64 = 1;

/// The kind of a stream that `createWriteStream` opened.
pub(crate) const WRITE_FILE: i64 = 2;

/// Read streams that are flowing, by cell, with what stops them, so that a readline Interface that closes stops reading
/// its input as Node pauses it: a program that closed its Interface on a terminal's stdin then exits.
static mut FLOWING: BTreeMap<u64, std::rc::Rc<tokio::sync::Notify>> = BTreeMap::new();

/// Read streams whose `data` is strings in this encoding (`setEncoding`) instead of Buffers, until they end.
static mut ENCODINGS: BTreeMap<u64, Vec<u8>> = BTreeMap::new();

/// Stops a flowing read stream: no more `data`, and no `end`.
pub(crate) unsafe fn pause(e: u64) {
    if let Some(stop) = FLOWING.remove(&e) { stop.notify_one() }
}

/// Whether `fd` is one of the standard streams, which a stream never closes.
fn standard(fd: i32) -> bool { (0..=2).contains(&fd) }

/// Starts a file read stream flowing, as Node does when a `data` listener is added: its chunks are emitted as
/// `data` Buffers from the event loop, then `end` and `close`. The fd moves into the task, so a second `data`
/// listener (or `pipe`, which also takes the fd) does not read the file twice.
unsafe fn flow(e: u64) {
    let fd = int_of(field(e, 3)) as i32;
    if fd < 0 { return }
    put(e, 3, imm(-1));
    let stop = std::rc::Rc::new(tokio::sync::Notify::new());
    FLOWING.insert(e, stop.clone());
    let e = Own::share(e);
    spawn(async move {
        // A blocking thread reads ahead at most a few chunks; the event loop turns each into a Buffer for the listeners.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(4);
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let mut file = std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(fd));
            loop {
                let mut buf = vec![0u8; 64 * 1024];
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.truncate(n);
                        if tx.blocking_send(Ok(buf)).is_err() { break }
                    }
                    Err(err) => {
                        let _ = tx.blocking_send(Err(err));
                        break;
                    }
                }
            }
            if !standard(fd) { drop(std::mem::ManuallyDrop::into_inner(file)) }
        });
        // Bytes of a UTF-8 character that a chunk ended in the middle of, for a stream with an encoding.
        let mut carry = Vec::new();
        loop {
            let next = tokio::select! {
                next = rx.recv() => next,
                _ = stop.notified() => return,
            };
            let Some(next) = next else { break };
            match next {
                Ok(bytes) => {
                    let chunk = match ENCODINGS.get(&e.raw()) {
                        Some(enc) => Own(decode(enc, &mut carry, bytes)),
                        None => Own(crate::buffer::new_buf(&[&bytes])),
                    };
                    emit_args(e.raw(), b"data", &[chunk.raw()]);
                }
                Err(err) => {
                    FLOWING.remove(&e.raw());
                    ENCODINGS.remove(&e.raw());
                    let msg = Own(err_cell(&format!("{err}, read")));
                    emit_args(e.raw(), b"error", &[msg.raw()]);
                    emit(e.raw(), b"close");
                    return;
                }
            }
        }
        FLOWING.remove(&e.raw());
        ENCODINGS.remove(&e.raw());
        if !carry.is_empty() {
            let rest = Own(new_str(&[&carry]));
            emit_args(e.raw(), b"data", &[rest.raw()]);
        }
        emit(e.raw(), b"end");
        emit(e.raw(), b"close");
    });
}

/// A chunk as a string in `enc`, as Node's StringDecoder makes it: in UTF-8 a character split between chunks waits in
/// `carry` for the rest of it.
unsafe fn decode(enc: &[u8], carry: &mut Vec<u8>, bytes: Vec<u8>) -> u64 {
    if !matches!(encoding(enc), crate::buffer::Enc::Utf8) {
        return new_str(&[&crate::buffer::decode(&bytes, encoding(enc))]);
    }
    carry.extend_from_slice(&bytes);
    let whole = match std::str::from_utf8(carry) {
        Ok(_) => carry.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => carry.len(),
    };
    let rest = carry.split_off(whole);
    let s = new_str(&[carry]);
    *carry = rest;
    s
}

crate::effect_fn!(rt_ee_on, ee_on_code(e, name, cb) {
    add_listener(e, name, cb, false, false);
    UNIT
});

crate::effect_fn!(rt_ee_once, ee_once_code(e, name, cb) {
    add_listener(e, name, cb, false, true);
    UNIT
});

crate::effect_fn!(rt_ee_prepend, ee_prepend_code(e, name, cb) {
    add_listener(e, name, cb, true, false);
    UNIT
});

crate::effect_fn!(rt_ee_prepend_once, ee_prepend_once_code(e, name, cb) {
    add_listener(e, name, cb, true, true);
    UNIT
});

crate::effect_fn!(rt_ee_off, ee_off_code(e, name, cb) {
    let old = listeners(e);
    let n = *old.add(1) as usize;
    let want = utf8(name);
    let at = (0..n).step_by(3).filter(|&i| &utf8(*old.add(2 + i))[..] == &*want && *old.add(3 + i) == cb).next_back();
    if let Some(at) = at {
        let l = rt_alloc(ARR, 1 + n as u64 - 3);
        *l.add(1) = (n - 3) as u64;
        let mut j = 0;
        for i in 0..n {
            if i == at || i == at + 1 || i == at + 2 { continue }
            let v = *old.add(2 + i);
            inc(v);
            *l.add(2 + j) = v;
            j += 1;
        }
        put(e, 0, l as u64);
    }
    UNIT
});

crate::effect_fn!(rt_ee_listener_count, ee_listener_count_code(e, name) {
    let old = listeners(e);
    let n = *old.add(1) as usize;
    let want = utf8(name);
    let count = (0..n).step_by(3).filter(|&i| &utf8(*old.add(2 + i))[..] == &*want).count();
    imm(count as i64)
});

crate::effect_fn!(rt_ee_new, ee_new_code() { stream(0, b"", -1) });

crate::effect_fn!(rt_stream_read_chunk, stream_read_chunk_code(use_buf, use_str, chunk) {
    let f = if chunk & 1 == 0 && matches!(tag(chunk as *mut u64), STR | WSTR) { use_str } else { use_buf };
    inc(f);
    inc(chunk);
    let eff = rt_apply(f, chunk);
    rt_apply(eff, UNIT)
});

/// Writes to a stream: a file stream (stdout and stderr among them) writes to its descriptor at once, so output keeps
/// its order with `console.log`'s; a pipe or socket queues the bytes for its writer task. The result is whether the
/// bytes were taken, which Node uses for backpressure; a failed file write emits `error`.
pub(crate) unsafe fn write_bytes(w: u64, bytes: Vec<u8>) -> u64 {
    if int_of(field(w, 1)) == WRITE_FILE {
        let fd = stream_id(w) as i32;
        let mut done = 0;
        while done < bytes.len() {
            let n = libc::write(fd, bytes[done..].as_ptr() as *const libc::c_void, bytes.len() - done);
            if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted { continue }
            if n <= 0 {
                let msg = if fd < 0 { "write after end".to_string() } else { format!("{}, write", std::io::Error::last_os_error()) };
                let err = Own(err_cell(&msg));
                emit_args(w, b"error", &[err.raw()]);
                return FALSE;
            }
            done += n as usize;
        }
        return TRUE;
    }
    let id = stream_id(w);
    if PIPE_WRITERS.get(&id).is_some_and(|tx| tx.send(Some(bytes)).is_ok()) { TRUE } else { FALSE }
}

/// Calls a write's or an end's callback (`EffectFn1 (Nullable Error) Unit`) with null from the event loop, after the
/// current code, as Node calls it.
unsafe fn later(cb: u64) {
    let cb = Own::share(cb);
    spawn(async move { dec(rt_apply(rt_apply(cb.into_raw(), NULLISH), UNIT)) });
}

crate::effect_fn!(rt_stream_write, stream_write_code(w, buf) {
    write_bytes(w, data(buf).to_vec())
});

crate::effect_fn!(rt_stream_write_cb, stream_write_cb_code(w, buf, cb) {
    let ok = write_bytes(w, data(buf).to_vec());
    later(cb);
    ok
});

crate::effect_fn!(rt_stream_write_string, stream_write_string_code(w, s, enc) {
    write_bytes(w, encode(&utf8(s), encoding(&utf8(enc))))
});

crate::effect_fn!(rt_stream_write_string_cb, stream_write_string_cb_code(w, s, enc, cb) {
    let ok = write_bytes(w, encode(&utf8(s), encoding(&utf8(enc))));
    later(cb);
    ok
});

/// Ends a writable stream. A file stream closes its descriptor (never a standard one's) and emits `finish` and `close`
/// from the event loop, so listeners added after `end` still hear them, as on Node.
unsafe fn end(w: u64) {
    if int_of(field(w, 1)) == WRITE_FILE {
        let fd = stream_id(w) as i32;
        if fd < 0 { return }
        if !standard(fd) {
            libc::close(fd);
            put(w, 3, imm(-1));
        }
        let w = Own::share(w);
        spawn(async move {
            emit(w.raw(), b"finish");
            if !standard(fd) { emit(w.raw(), b"close") }
        });
        return;
    }
    close_pipe_writer(stream_id(w));
    emit(w, b"finish");
    if int_of(field(w, 1)) != SOCKET { emit(w, b"close") }
}

crate::effect_fn!(rt_stream_end, stream_end_code(w) {
    end(w);
    UNIT
});

crate::effect_fn!(rt_stream_end_cb, stream_end_cb_code(w, cb) {
    end(w);
    later(cb);
    UNIT
});

crate::effect_fn!(rt_stream_destroy, stream_destroy_code(w) {
    match int_of(field(w, 1)) {
        SOCKET => crate::net::stop(stream_id(w)),
        READ_FILE | WRITE_FILE => {
            pause(w);
            let fd = stream_id(w) as i32;
            if fd >= 0 && !standard(fd) {
                libc::close(fd);
                put(w, 3, imm(-1));
            }
            emit(w, b"close");
        }
        _ => {
            close_pipe_writer(stream_id(w));
            emit(w, b"close");
        }
    }
    UNIT
});

// `setEncoding`: the stream's `data` is strings from the next chunk on.
crate::effect_fn!(rt_stream_set_encoding, stream_set_encoding_code(r, enc) {
    ENCODINGS.insert(r, utf8(enc).to_vec());
    UNIT
});

crate::effect_fn!(rt_stream_pipe, stream_pipe_code(r, w) {
    let (r, w) = (Own::share(r), Own::share(w));
    spawn(async move {
        let rf = int_of(field(r.raw(), 3)) as i32;
        let wf = int_of(field(w.raw(), 3)) as i32;
        if rf < 0 || wf < 0 { return }
        put(r.raw(), 3, imm(-1));
        // Piping into stdout or stderr leaves it open for later writes, as Node does.
        if !standard(wf) { put(w.raw(), 3, imm(-1)) }
        let res = tokio::task::spawn_blocking(move || {
            let mut src = std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(rf));
            let mut dst = std::mem::ManuallyDrop::new(std::fs::File::from_raw_fd(wf));
            let res = std::io::copy(&mut *src, &mut *dst);
            if !standard(rf) { drop(std::mem::ManuallyDrop::into_inner(src)) }
            if !standard(wf) { drop(std::mem::ManuallyDrop::into_inner(dst)) }
            res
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
