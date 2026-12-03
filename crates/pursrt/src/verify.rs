//! `Test.Assert.assertImpl` and `Effect.Console.error`, so the corpus can run the Node packages' own tests before the
//! assert and console areas merge. Kept in its own commit so that it can be dropped at merge.
use super::*;
use crate::effect::{cap, effect};
use crate::string::bytes;
use std::io::Write;

#[no_mangle]
pub unsafe extern "C" fn rt_assert(message: u64, success: u64) -> u64 { effect(assert_code, &[message, success]) }

extern "C" fn assert_code(f: u64, _: u64) -> u64 {
    unsafe {
        if cap(f, 1) == TRUE { return UNIT }
        crate::node::uncaught(&String::from_utf8_lossy(bytes(cap(f, 0))))
    }
}

#[no_mangle]
pub unsafe extern "C" fn rt_console_error(s: u64) -> u64 { effect(error_code, &[s]) }

extern "C" fn error_code(f: u64, _: u64) -> u64 {
    unsafe {
        let _ = std::io::stderr().write_all(bytes(cap(f, 0))).and_then(|_| std::io::stderr().write_all(b"\n"));
        UNIT
    }
}
