//! `Data.Lazy`: a memoizing thunk cell `[rc | LAZY | 2][thunk, BUSY or UNIT once evaluated][value]`. `defer` keeps its
//! thunk, and `force` runs it once, keeps the value in the cell and returns that value owned. A force from inside its own
//! thunk ends the program, where the JavaScript version overflows the stack.
use super::*;

const BUSY: u64 = imm(1);

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_lazy_defer(thunk: u64) -> u64 {
    inc(thunk);
    let p = rt_alloc(LAZY, 2);
    *p.add(1) = thunk;
    *p.add(2) = UNIT;
    p as u64
}

/// Puts the thunk back when the thunk throws, so a later force runs it again, as `Data.Lazy` does.
struct Restore(*mut u64, u64);

impl Drop for Restore {
    fn drop(&mut self) { unsafe { *self.0.add(1) = self.1 } }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_lazy_force(l: u64) -> u64 {
    let p = l as *mut u64;
    match *p.add(1) {
        BUSY => crate::string::throw("Data.Lazy.force: the thunk forces its own Lazy."),
        st if st & 1 == 0 => {
            *p.add(1) = BUSY;
            inc(st);
            let restore = Restore(p, st);
            let v = rt_apply(st, UNIT);
            std::mem::forget(restore);
            *p.add(2) = v;
            dec(st);
            *p.add(1) = UNIT;
            crate::cycle::forced(l, v);
        }
        _ => {}
    }
    let v = *p.add(2);
    inc(v);
    v
}
