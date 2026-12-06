//! The personality routine of generated code (Itanium C++ ABI). A throw unwinds through the generated frames in
//! two phases. Generated frames never catch, so the search phase passes them by, and `catching` in effect.rs is the
//! catch. In the cleanup phase a frame with landing pads resumes at the pad of its call site, which releases what
//! the frame owned and calls `_Unwind_Resume` to go on. The call sites come from the frame's LSDA: a u32 count, then
//! pairs of u32 offsets (return address, landing pad), both relative to the function's start.
//!
//! The same unwind tables give `Error`s their stack traces: `backtrace` walks the frames with `_Unwind_Backtrace`
//! and names each generated one from the compiler's `pursc_frames` table, so traces work in stripped binaries.
use std::ffi::c_void;
use std::os::raw::c_int;

const URC_NO_REASON: c_int = 0;
const URC_NORMAL_STOP: c_int = 4;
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
    fn _Unwind_Backtrace(trace: extern "C" fn(*mut c_void, *mut c_void) -> c_int, arg: *mut c_void) -> c_int;
}

/// One entry of the compiler's `pursc_frames` table: where a generated function starts, and the PureScript
/// declaration it came from.
#[repr(C)]
struct Frame { start: usize, name: *const u8, len: usize }

/// Generated functions by start address, sorted on the first trace.
static mut FRAMES: Vec<(usize, &'static [u8])> = Vec::new();
static mut TABLE: (*const Frame, usize) = (std::ptr::null(), 0);

/// Frames a trace names at most, as in Node's default `Error.stackTraceLimit`.
const LIMIT: usize = 10;

/// Takes the compiler's table, a count followed by that many `Frame`s.
#[cfg(not(test))]
pub(crate) unsafe fn register(table: *const usize) { TABLE = (table.add(1) as *const Frame, *table) }

/// The generated frames on the stack, innermost first, as Node's `    at name` lines. A run of frames from one
/// declaration (its closures and local functions) is one line.
pub(crate) unsafe fn backtrace() -> Vec<u8> {
    if TABLE.1 == 0 { return vec![] }
    if FRAMES.is_empty() {
        let table = std::slice::from_raw_parts(TABLE.0, TABLE.1);
        FRAMES = table.iter().map(|f| (f.start, std::slice::from_raw_parts(f.name, f.len))).collect();
        FRAMES.sort_unstable_by_key(|f| f.0);
    }
    let mut names: Vec<&'static [u8]> = vec![];
    _Unwind_Backtrace(visit, &mut names as *mut _ as *mut c_void);
    let mut out = vec![];
    for name in names {
        if !out.is_empty() { out.push(b'\n') }
        out.extend_from_slice(b"    at ");
        out.extend_from_slice(name);
    }
    out
}

extern "C" fn visit(ctx: *mut c_void, names: *mut c_void) -> c_int {
    unsafe {
        let names = &mut *(names as *mut Vec<&'static [u8]>);
        let start = _Unwind_GetRegionStart(ctx);
        if let Ok(i) = FRAMES.binary_search_by_key(&start, |f| f.0) {
            let name = FRAMES[i].1;
            if names.last() != Some(&name) { names.push(name) }
        }
        if names.len() == LIMIT { URC_NORMAL_STOP } else { URC_NO_REASON }
    }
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
