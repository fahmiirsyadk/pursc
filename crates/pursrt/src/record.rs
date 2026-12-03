//! `Record.Unsafe`: records addressed by a name string. Each pair of a record cell is `[label, value]`, where a label
//! is an immediate. The last argument is the program's label table (a record cell of `[name, label]` pairs), which
//! maps the name to its label. A new record is a copy, as in Record.Unsafe's JS.
use super::*;
use crate::string::utf8;

unsafe fn pairs<'a>(p: *mut u64) -> &'a [u64] { std::slice::from_raw_parts(p.add(1), fields(p)) }

unsafe fn label(name: u64, table: u64) -> Option<u64> {
    pairs(table as *mut u64).chunks_exact(2).find(|c| utf8(c[0]) == utf8(name)).map(|c| c[1])
}

unsafe fn record(kv: &[u64]) -> u64 {
    let q = rt_alloc(REC, kv.len() as u64);
    std::ptr::copy_nonoverlapping(kv.as_ptr(), q.add(1), kv.len());
    q as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_record_has(name: u64, r: u64, table: u64) -> u64 {
    match label(name, table) {
        Some(l) if pairs(r as *mut u64).chunks_exact(2).any(|c| c[0] == l) => TRUE,
        _ => FALSE,
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_record_get(name: u64, r: u64, table: u64) -> u64 {
    let v = field(r, label(name, table).expect("record label"));
    inc(v);
    v
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_record_set(name: u64, v: u64, r: u64, table: u64) -> u64 {
    let l = label(name, table).expect("record label");
    let (mut kv, mut found) = (vec![], false);
    for c in pairs(r as *mut u64).chunks_exact(2) {
        let x = if c[0] == l { found = true; v } else { c[1] };
        inc(x);
        kv.extend([c[0], x]);
    }
    if !found {
        inc(v);
        kv.extend([l, v]);
    }
    record(&kv)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_record_delete(name: u64, r: u64, table: u64) -> u64 {
    let l = label(name, table);
    let mut kv = vec![];
    for c in pairs(r as *mut u64).chunks_exact(2).filter(|c| Some(c[0]) != l) {
        inc(c[1]);
        kv.extend([c[0], c[1]]);
    }
    record(&kv)
}
