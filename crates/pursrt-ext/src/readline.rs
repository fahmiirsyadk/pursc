//! `node:readline`'s `Interface` over a readable stream: `createInterface` listens to the input's `data` and `end`,
//! splits what arrives into lines, and emits `line` for each and `close` at the end, as Node does for a file, a pipe or
//! a socket. The Interface is an emitter cell of its own kind, whose fd slot is the key of its state here. Terminal
//! features (prompts, history, completion, cursor movement) are not implemented.
use super::*;
use crate::stream::{emit, emit_args, next_stream_id, stream, stream_id};
use std::collections::BTreeMap;

/// The kind of an Interface's emitter cell.
const INTERFACE: i64 = 7;

/// Bytes of the line still being read, and whether the last byte seen was a `\r`, so that a `\n` right after it
/// (even in the next chunk) ends no second line. An Interface that has closed has no entry.
#[derive(Default)]
struct Lines {
    partial: Vec<u8>,
    after_cr: bool,
}

static mut OPEN: BTreeMap<i64, Lines> = BTreeMap::new();

unsafe fn key(s: &str) -> u64 { new_str(&[s.as_bytes()]) }

crate::effect_fn!(rt_readline_create_interface, readline_create_interface_code(opts) {
    let k = Own(key("input"));
    let input = Own(rt_obj_unsafe_index(opts, k.raw()));
    let id = next_stream_id();
    let iface = stream(INTERFACE, b"", id);
    OPEN.insert(id, Lines::default());
    // `end` first: a file stream starts reading when it gets a `data` listener.
    let on_end = Own(effect(end_code, &[iface]));
    let on_data = Own(closure(data_code, &[iface]));
    for (name, cb) in [("end", &on_end), ("data", &on_data)] {
        let n = Own(key(name));
        crate::stream::add_listener(input.raw(), n.raw(), cb.raw(), false, false);
    }
    iface
});

crate::effect_fn!(rt_readline_close, readline_close_code(iface) {
    close(iface);
    UNIT
});

/// A one-argument closure over `caps` (borrowed); `effect` builds the same cell, which the listener's caller applies
/// to the chunk instead of to unit.
unsafe fn closure(code: extern "C-unwind" fn(u64, u64) -> u64, caps: &[u64]) -> u64 { effect(code, caps) }

/// The `data` listener: `chunk -> Effect Unit`, so applying it to the chunk (owned) returns the effect.
extern "C-unwind" fn data_code(f: u64, chunk: u64) -> u64 {
    unsafe {
        let e = effect(feed_code, &[cap(f, 0), chunk]);
        dec(chunk);
        e
    }
}

extern "C-unwind" fn feed_code(f: u64, _: u64) -> u64 {
    unsafe {
        let iface = cap(f, 0);
        let chunk = cap(f, 1);
        let text;
        let bytes: &[u8] = if chunk & 1 == 0 && matches!(tag(chunk as *mut u64), STR | WSTR) {
            text = utf8(chunk);
            &text
        } else {
            crate::buffer::data(chunk)
        };
        for line in split(stream_id(iface), bytes) {
            // A listener may close the Interface; Node emits no line after that.
            if !OPEN.contains_key(&stream_id(iface)) { break }
            let s = Own(new_str(&[&line]));
            emit_args(iface, b"line", &[s.raw()]);
        }
        UNIT
    }
}

/// The complete lines in `bytes` after what an earlier chunk left, ended by `\n`, `\r\n` or a lone `\r` as Node's
/// readline ends them. The rest waits for the next chunk.
unsafe fn split(id: i64, bytes: &[u8]) -> Vec<Vec<u8>> {
    let Some(st) = OPEN.get_mut(&id) else { return Vec::new() };
    let mut lines = Vec::new();
    for &b in bytes {
        match b {
            b'\n' if st.after_cr => st.after_cr = false,
            b'\n' | b'\r' => {
                st.after_cr = b == b'\r';
                lines.push(std::mem::take(&mut st.partial));
            }
            _ => {
                st.after_cr = false;
                st.partial.push(b);
            }
        }
    }
    lines
}

extern "C-unwind" fn end_code(f: u64, _: u64) -> u64 {
    unsafe {
        let iface = cap(f, 0);
        let rest = OPEN.get_mut(&stream_id(iface)).map(|st| std::mem::take(&mut st.partial)).unwrap_or_default();
        if !rest.is_empty() {
            let s = Own(new_str(&[&rest]));
            emit_args(iface, b"line", &[s.raw()]);
        }
        close(iface);
        UNIT
    }
}

/// Emits `close` once: from `rl.close()` or at the input's end, whichever comes first.
unsafe fn close(iface: u64) {
    if OPEN.remove(&stream_id(iface)).is_some() { emit(iface, b"close") }
}
