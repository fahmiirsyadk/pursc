//! The personality routine of generated code (Itanium C++ ABI). A throw unwinds through the generated frames in
//! two phases. Generated frames never catch, so the search phase passes them by, and `catching` in effect.rs is the
//! catch. In the cleanup phase a frame with landing pads resumes at the pad of its call site, which releases what
//! the frame owned and calls `_Unwind_Resume` to go on. The call sites come from the frame's LSDA: a u32 count, then
//! pairs of u32 offsets (return address, landing pad), both relative to the function's start.
use std::ffi::c_void;
use std::os::raw::c_int;

const URC_FATAL_PHASE1_ERROR: c_int = 3;
const URC_INSTALL_CONTEXT: c_int = 7;
const URC_CONTINUE_UNWIND: c_int = 8;
const UA_CLEANUP_PHASE: c_int = 2;

extern "C" {
    fn _Unwind_GetLanguageSpecificData(ctx: *mut c_void) -> *const u32;
    fn _Unwind_GetRegionStart(ctx: *mut c_void) -> usize;
    fn _Unwind_GetIP(ctx: *mut c_void) -> usize;
    fn _Unwind_SetGR(ctx: *mut c_void, index: c_int, value: usize);
    fn _Unwind_SetIP(ctx: *mut c_void, value: usize);
}

#[no_mangle]
pub unsafe extern "C" fn pursc_personality(version: c_int, actions: c_int, _class: u64, exc: *mut c_void, ctx: *mut c_void) -> c_int {
    if version != 1 { return URC_FATAL_PHASE1_ERROR }
    if actions & UA_CLEANUP_PHASE == 0 { return URC_CONTINUE_UNWIND }
    let lsda = _Unwind_GetLanguageSpecificData(ctx);
    if lsda.is_null() { return URC_CONTINUE_UNWIND }
    let start = _Unwind_GetRegionStart(ctx);
    let ret = (_Unwind_GetIP(ctx) - start) as u32;
    for i in 0..*lsda as usize {
        let (site, pad) = (*lsda.add(1 + 2 * i), *lsda.add(2 + 2 * i));
        if site == ret {
            _Unwind_SetGR(ctx, 0, exc as usize);
            _Unwind_SetGR(ctx, 1, 0);
            _Unwind_SetIP(ctx, start + pad as usize);
            return URC_INSTALL_CONTEXT;
        }
    }
    URC_CONTINUE_UNWIND
}
