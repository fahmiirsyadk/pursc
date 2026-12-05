//! `Record.Unsafe`: records addressed by a name string. Each pair of a record cell is `[label, value]`, where a label
//! is an immediate. The last argument is the program's label table (a record cell of `[name, label]` pairs), which
//! maps the name to its label. A new record is a copy, as in Record.Unsafe's JS.
use super::*;
use crate::aff::Own;
use crate::string::utf8;

pub(crate) unsafe fn pairs<'a>(p: *mut u64) -> &'a [u64] { std::slice::from_raw_parts(p.add(1), fields(p)) }

unsafe fn label(name: u64, table: u64) -> Option<u64> {
    let want = utf8(name);
    if let Some(l) = pairs(table as *mut u64).chunks_exact(2).find(|c| utf8(c[0]) == want).map(|c| c[1]) {
        return Some(l);
    }
    EXTRA.iter().position(|k| k.as_slice() == &*want).map(|i| imm((1 << 40) + i as i64))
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
    let found = label(name, table).and_then(|l| pairs(r as *mut u64).chunks_exact(2).find(|c| c[0] == l).map(|c| c[1]));
    let Some(v) = found else {
        crate::string::throw(&format!("Record.Unsafe.unsafeGet: no field {}", String::from_utf8_lossy(&utf8(name))))
    };
    inc(v);
    v
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_record_set(name: u64, v: u64, r: u64, table: u64) -> u64 {
    let l = label_or_new(name, table);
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

/// Labels that no record literal of the program has, numbered past the program's labels, one per name for the process.
static mut EXTRA: Vec<Vec<u8>> = Vec::new();

unsafe fn label_or_new(name: u64, table: u64) -> u64 {
    if let Some(l) = label(name, table) { return l }
    let key = utf8(name).into_owned();
    let i = match EXTRA.iter().position(|k| *k == key) {
        Some(i) => i,
        None => { EXTRA.push(key); EXTRA.len() - 1 }
    };
    imm((1 << 40) + i as i64)
}

/// The name of label `l` as an owned string: from the program's table, or from the labels made at run time.
pub(crate) unsafe fn label_name(l: u64, table: u64) -> u64 {
    if let Some(c) = pairs(table as *mut u64).chunks_exact(2).find(|c| c[1] == l) {
        inc(c[0]);
        return c[0];
    }
    crate::string::new_str(&[&EXTRA[(((l as i64) >> 1) - (1 << 40)) as usize]])
}

/// The index of the label word of `l` in a pair list, if present.
fn at(kv: &[u64], l: u64) -> Option<usize> { kv.chunks_exact(2).position(|c| c[0] == l).map(|i| 2 * i) }

/// The pairs of an owned record, as owned values. A unique record gives up its values and its cell; a shared one is
/// copied, and its reference is released.
unsafe fn open(r: u64) -> Vec<u64> {
    let p = r as *mut u64;
    let kv = pairs(p).to_vec();
    if *(p as *mut u32) == 1 {
        rt_free_raw(p);
    } else {
        for c in kv.chunks_exact(2) { inc(c[1]) }
        dec(r);
    }
    kv
}

/// Sets `l` to `v`, which is borrowed: the old value is released, or the pair is appended.
unsafe fn set_borrowed(kv: &mut Vec<u64>, l: u64, v: u64) {
    inc(v);
    match at(kv, l) {
        Some(i) => { dec(kv[i + 1]); kv[i + 1] = v }
        None => kv.extend([l, v]),
    }
}

/// `Record.Builder.copyRecord`: a shallow copy of a borrowed record.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_builder_copy(r: u64) -> u64 {
    let mut kv = vec![];
    for c in pairs(r as *mut u64).chunks_exact(2) {
        kv.extend([c[0], c[1]]);
        inc(c[1]);
    }
    record(&kv)
}

/// `Record.Builder.unsafeInsert` on an owned record: in place when it is unique and the label is present.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_builder_insert(name: u64, a: u64, r: u64, table: u64) -> u64 {
    let l = label_or_new(name, table);
    let p = r as *mut u64;
    if *(p as *mut u32) == 1 {
        if let Some(c) = std::slice::from_raw_parts_mut(p.add(1), fields(p)).chunks_exact_mut(2).find(|c| c[0] == l) {
            inc(a);
            dec(c[1]);
            c[1] = a;
            return r;
        }
    }
    let mut kv = open(r);
    set_borrowed(&mut kv, l, a);
    record(&kv)
}

/// `Record.Builder.unsafeModify` on an owned record: the field's value goes to `f` and its result is stored, in
/// place when the record is unique and the label is present. A missing field is `f undefined`, as in JS.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_builder_modify(name: u64, f: u64, r: u64, table: u64) -> u64 {
    let l = label_or_new(name, table);
    let p = r as *mut u64;
    if *(p as *mut u32) == 1 {
        if let Some(c) = std::slice::from_raw_parts_mut(p.add(1), fields(p)).chunks_exact_mut(2).find(|c| c[0] == l) {
            let v = std::mem::replace(&mut c[1], UNIT);
            inc(f);
            let rec = Own(r);
            c[1] = rt_apply(f, v);
            return rec.into_raw();
        }
    }
    let mut kv = open(r);
    let (v, i) = match at(&kv, l) { Some(i) => (kv[i + 1], Some(i)), None => (UNIT, None) };
    inc(f);
    let nv = rt_apply(f, v);
    match i {
        Some(i) => kv[i + 1] = nv,
        None => kv.extend([l, nv]),
    }
    record(&kv)
}

/// `Record.Builder.unsafeDelete` on an owned record.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_builder_delete(name: u64, r: u64, table: u64) -> u64 {
    let l = label_or_new(name, table);
    let mut kv = open(r);
    if let Some(i) = at(&kv, l) {
        dec(kv[i + 1]);
        kv.drain(i..i + 2);
    }
    record(&kv)
}

/// `Record.Builder.unsafeRename` on an owned record, as JS does it: `to` is set to `from`'s value (undefined when
/// `from` is missing), then `from` is deleted, so renaming a field to its own name removes it.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_builder_rename(from: u64, to: u64, r: u64, table: u64) -> u64 {
    let (a, b) = (label_or_new(from, table), label_or_new(to, table));
    let mut kv = open(r);
    let v = at(&kv, a).map_or(UNIT, |i| kv[i + 1]);
    set_borrowed(&mut kv, b, v);
    if let Some(i) = at(&kv, a) {
        dec(kv[i + 1]);
        kv.drain(i..i + 2);
    }
    record(&kv)
}

/// `unsafeUnionFn r1 r2`: the fields of `r2`, overridden by those of `r1`, as a new record.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_record_union(r1: u64, r2: u64) -> u64 {
    let mut kv = vec![];
    for c in pairs(r2 as *mut u64).chunks_exact(2) { set_borrowed(&mut kv, c[0], c[1]) }
    for c in pairs(r1 as *mut u64).chunks_exact(2) { set_borrowed(&mut kv, c[0], c[1]) }
    record(&kv)
}
