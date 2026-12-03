//! `Data.Nullable`: `null` is an immediate that no Int can be, since Ints are 32 bits, so `nullable` tells it from
//! every value. A non-null value is the value itself.
use super::*;

pub(crate) const NULLISH: u64 = imm(i32::MIN as i64 - 1);

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_nullable_null() -> u64 { NULLISH }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_nullable_not_null(a: u64) -> u64 { inc(a); a }

/// `nullable a r f`, with the three borrowed; the result is owned.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_nullable(a: u64, r: u64, f: u64) -> u64 {
    if a == NULLISH {
        inc(r);
        return r;
    }
    inc(f);
    inc(a);
    rt_apply(f, a)
}
