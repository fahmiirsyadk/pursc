//! Numbers: Int output. Int arithmetic is inline in generated code.
use crate::string::new_str;

#[no_mangle]
pub unsafe extern "C" fn rt_show_int(n: i64) -> u64 { new_str(&[(n >> 1).to_string().as_bytes()]) }
