//! `node:readline`'s `Interface` over a readable stream: `createInterface` listens to the input's `data` and `end`,
//! splits what arrives into lines, and emits `line` for each and `close` at the end, as Node does for a file, a pipe,
//! a socket or stdin. With an `output` stream it also writes prompts: `question` writes its query and passes the next
//! line to its callback instead of emitting it, and `prompt` writes the prompt (`> ` unless `prompt` or `setPrompt`
//! gave another). The Interface is an emitter cell of its own kind, whose fd slot is the key of its state here.
//! On a terminal the line editing and echo are the terminal's own; history, completion and cursor movement are not
//! implemented.
use super::*;
use crate::stream::{emit, emit_args, next_stream_id, stream, stream_id};
use std::collections::BTreeMap;

/// The kind of an Interface's emitter cell.
const INTERFACE: i64 = 7;

/// An open Interface: bytes of the line still being read, and whether the last byte seen was a `\r`, so that a `\n`
/// right after it (even in the next chunk) ends no second line; its input and output streams, its prompt, and the
/// callback of a `question` waiting for its answer. An Interface that has closed has no entry.
struct Lines {
    partial: Vec<u8>,
    after_cr: bool,
    input: Own,
    output: Option<Own>,
    prompt: Vec<u8>,
    answer: Option<Own>,
}

static mut OPEN: BTreeMap<i64, Lines> = BTreeMap::new();

unsafe fn key(s: &str) -> u64 { new_str(&[s.as_bytes()]) }

/// The option `name` of `createInterface`'s options object, if it was given.
unsafe fn option(opts: u64, name: &str) -> Option<Own> {
    let k = Own(key(name));
    match rt_obj_get(opts, k.raw()) {
        0 => None,
        v => Some(Own(v)),
    }
}

crate::effect_fn!(rt_readline_create_interface, readline_create_interface_code(opts) {
    let Some(input) = option(opts, "input") else { throw("readline.createInterface needs an input stream") };
    let output = option(opts, "output");
    let prompt = option(opts, "prompt").map_or_else(|| b"> ".to_vec(), |p| utf8(p.raw()).to_vec());
    let id = next_stream_id();
    let iface = stream(INTERFACE, b"", id);
    let input_raw = input.raw();
    OPEN.insert(id, Lines { partial: Vec::new(), after_cr: false, input, output, prompt, answer: None });
    // `end` first: a file stream starts reading when it gets a `data` listener.
    let on_end = Own(effect(end_code, &[iface]));
    let on_data = Own(closure(data_code, &[iface]));
    for (name, cb) in [("end", &on_end), ("data", &on_data)] {
        let n = Own(key(name));
        crate::stream::add_listener(input_raw, n.raw(), cb.raw(), false, false);
    }
    iface
});

crate::effect_fn!(rt_readline_close, readline_close_code(iface) {
    close(iface);
    UNIT
});

/// Writes to the Interface's output, if it has one.
unsafe fn write(iface: u64, bytes: &[u8]) {
    if let Some(out) = OPEN.get(&stream_id(iface)).and_then(|st| st.output.as_ref().map(|o| o.raw())) {
        crate::stream::write_bytes(out, bytes.to_vec());
    }
}

crate::effect_fn!(rt_readline_question, readline_question_code(iface, query, cb) {
    let Some(st) = OPEN.get_mut(&stream_id(iface)) else { return UNIT };
    // Node ignores a question asked while another waits for its answer.
    if st.answer.is_some() { return UNIT }
    st.answer = Some(Own::share(cb));
    write(iface, &utf8(query));
    UNIT
});

crate::effect_fn!(rt_readline_set_prompt, readline_set_prompt_code(iface, p) {
    if let Some(st) = OPEN.get_mut(&stream_id(iface)) { st.prompt = utf8(p).to_vec() }
    UNIT
});

crate::effect_fn!(rt_readline_get_prompt, readline_get_prompt_code(iface) {
    let p = OPEN.get(&stream_id(iface)).map(|st| st.prompt.clone()).unwrap_or_default();
    new_str(&[&p])
});

crate::effect_fn!(rt_readline_prompt, readline_prompt_code(iface) {
    let p = OPEN.get(&stream_id(iface)).map(|st| st.prompt.clone()).unwrap_or_default();
    write(iface, &p);
    UNIT
});

// `prompt(preserveCursor)`: the cursor is the terminal's, so this is `prompt`.
crate::effect_fn!(rt_readline_prompt_opts, readline_prompt_opts_code(_preserve, iface) {
    let p = OPEN.get(&stream_id(iface)).map(|st| st.prompt.clone()).unwrap_or_default();
    write(iface, &p);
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
            deliver(iface, &line);
        }
        UNIT
    }
}

/// A line goes to the `question` waiting for it, if one is, and otherwise to the `line` listeners.
unsafe fn deliver(iface: u64, line: &[u8]) {
    let s = Own(new_str(&[line]));
    match OPEN.get_mut(&stream_id(iface)).and_then(|st| st.answer.take()) {
        Some(cb) => dec(rt_apply(rt_apply(cb.into_raw(), s.into_raw()), UNIT)),
        None => emit_args(iface, b"line", &[s.raw()]),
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
        if !rest.is_empty() { deliver(iface, &rest) }
        close(iface);
        UNIT
    }
}

/// Emits `close` once: from `rl.close()` or at the input's end, whichever comes first. Closing stops reading the input,
/// as Node pauses it, so a program that closes its Interface on a terminal's stdin can exit.
unsafe fn close(iface: u64) {
    if let Some(st) = OPEN.remove(&stream_id(iface)) {
        crate::stream::pause(st.input.raw());
        drop(st);
        emit(iface, b"close");
    }
}
