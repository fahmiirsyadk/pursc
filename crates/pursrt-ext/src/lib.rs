//! The libraries a pursc program links only when it uses them: Node's path, process, buffer and fs, and
//! `Pursc.HTTP`. The core runtime is a separate archive, so everything here reaches it through the C ABI
//! that `sys` declares: the two archives share no object.
#![allow(static_mut_refs, clippy::missing_safety_doc)]
mod assets;
mod arraybuffer;
mod bigint;
mod buffer;
mod mime {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../mime.rs"));
}
mod child_process;
mod crypto;
mod fs;
mod http;
mod io;
mod net;
mod node;
mod path;
mod pg;
mod readline;
mod sqlite;
mod stream;
mod sys;
mod timer;
mod url;
mod workers;

#[allow(dead_code)]
mod registry {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../registry.rs"));
}

pub(crate) use registry::{label, ARR, BUF, BUFV, EMIT, ERR, NUM, REC, STR, WSTR};

pub(crate) use sys::*;

pub(crate) const TRUE: u64 = 3;
pub(crate) const FALSE: u64 = 1;
pub(crate) const UNIT: u64 = 1;
/// `Data.Nullable`'s null: an immediate no Int can be.
pub(crate) const NULLISH: u64 = imm(i32::MIN as i64 - 1);

pub(crate) const fn imm(n: i64) -> u64 { ((n << 1) | 1) as u64 }

/// `Just val` or `Nothing`, from the constructors a `...Impl` foreign is passed.
pub(crate) unsafe fn maybe_val(just: u64, nothing: u64, val: Option<Own>) -> u64 {
    match val {
        Some(cell) => {
            inc(just);
            rt_apply(just, cell.into_raw())
        }
        None => nothing,
    }
}

pub(crate) unsafe fn maybe_str(just: u64, nothing: u64, v: Option<String>) -> u64 {
    maybe_val(just, nothing, v.map(|s| Own(new_str(&[s.as_bytes()]))))
}

/// The elements of a borrowed array.
pub(crate) unsafe fn elems<'a>(a: u64) -> &'a [u64] { std::slice::from_raw_parts(rt_elems(a), rt_arr_len(a) as usize) }

pub(crate) unsafe fn field(r: u64, label: u64) -> u64 { rt_field(r, label) }

pub(crate) unsafe fn tag(p: *mut u64) -> u64 { rt_tag(p) }

pub(crate) unsafe fn fields(p: *mut u64) -> usize { rt_fields(p) as usize }

pub(crate) unsafe fn inc(v: u64) { rt_inc(v) }

pub(crate) unsafe fn dec(v: u64) { rt_dec(v) }

pub(crate) unsafe fn boxed_num(x: f64) -> u64 {
    let p = rt_alloc(NUM, 1);
    *p.add(1) = x.to_bits();
    p as u64
}

/// A string from UTF-8 bytes; invalid sequences become U+FFFD.
pub(crate) unsafe fn new_str(parts: &[&[u8]]) -> u64 {
    if parts.len() == 1 { return rt_new_str(parts[0].as_ptr(), parts[0].len() as u64) }
    let b = parts.concat();
    rt_new_str(b.as_ptr(), b.len() as u64)
}

/// The UTF-8 bytes of a borrowed string, freed on drop.
pub(crate) struct Text(*mut u8, usize);

impl Text {
    fn as_bytes(&self) -> &[u8] { unsafe { std::slice::from_raw_parts(self.0, self.1) } }
}

impl std::ops::Deref for Text {
    type Target = [u8];
    fn deref(&self) -> &[u8] { self.as_bytes() }
}

impl Drop for Text {
    fn drop(&mut self) { unsafe { rt_free_bytes(self.0, self.1 as u64) } }
}

/// The error a callback or an `error` listener receives: an `Error` cell, so `message` reads it.
pub(crate) unsafe fn err_cell(msg: &str) -> u64 {
    let p = rt_alloc(ERR, 1);
    *p.add(1) = new_str(&[msg.as_bytes()]);
    p as u64
}

pub(crate) unsafe fn utf8(s: u64) -> Text {
    let mut n = 0u64;
    let p = rt_utf8(s, &mut n);
    Text(p, n as usize)
}

pub(crate) unsafe fn text(s: u64) -> String { String::from_utf8_lossy(&utf8(s)).into_owned() }

/// A closure cell `[code address][captured values...]` over `caps`, which are borrowed.
pub(crate) unsafe fn effect(code: extern "C-unwind" fn(u64, u64) -> u64, caps: &[u64]) -> u64 { rt_effect(code, caps.as_ptr(), caps.len() as u64) }

pub(crate) unsafe fn cap(f: u64, i: usize) -> u64 { rt_cap(f, i as u64) }

/// Ends the process as an uncaught exception does: the message on stderr, status 1.
pub(crate) fn uncaught(msg: &str) -> ! { unsafe { rt_uncaught(msg.as_ptr(), msg.len() as u64) } }

/// Throws an `Error` with `msg` as its message: `catchException`, `try` and Aff's error channel catch it, and a
/// throw with nothing open ends the process as `uncaught` does. This is how Node's failures reach PureScript.
pub(crate) fn throw(msg: &str) -> ! { unsafe { rt_throw(msg.as_ptr(), msg.len() as u64) } }

/// An owned reference to a value. Dropping it releases the reference.
pub(crate) struct Own(u64);

impl Own {
    pub(crate) fn share(v: u64) -> Own { unsafe { inc(v) }; Own(v) }
    pub(crate) fn raw(&self) -> u64 { self.0 }
    pub(crate) fn into_raw(self) -> u64 { let v = self.0; std::mem::forget(self); v }
}

impl Drop for Own {
    fn drop(&mut self) { unsafe { dec(self.0) } }
}
