//! `Effect.Timer` (js-timers): `setTimeout` and `setInterval` as tasks on the program's event loop, so a pending timer keeps
//! the program alive until it fires or is cleared. Ids are distinct immediates; clearing an unknown or fired id does nothing.
use super::*;
use crate::buffer::int_of;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::oneshot;

static mut TIMERS: BTreeMap<i64, oneshot::Sender<()>> = BTreeMap::new();
static mut NEXT_ID: i64 = 0;

/// Runs `f` after `ms` milliseconds, and every `ms` after that while `repeat`, until the timer is cleared. Node runs a
/// delay below 1 ms as 1 ms.
unsafe fn start(ms: i64, f: u64, repeat: bool) -> u64 {
    NEXT_ID += 1;
    let id = NEXT_ID;
    let (cancel, mut cancelled) = oneshot::channel::<()>();
    TIMERS.insert(id, cancel);
    let f = Own::share(f);
    let delay = Duration::from_millis(ms.max(1) as u64);
    spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = &mut cancelled => break,
            }
            if !repeat { TIMERS.remove(&id); }
            dec(rt_apply(Own::share(f.raw()).into_raw(), UNIT));
            if !repeat { break }
        }
    });
    imm(id)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_set_timeout(ms: u64, f: u64, _: u64) -> u64 { start(int_of(ms), f, false) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_set_interval(ms: u64, f: u64, _: u64) -> u64 { start(int_of(ms), f, true) }

/// Clears every timer still set: the server has stopped on a signal, which on Node would end the program.
pub(crate) unsafe fn clear_all() {
    for (_, cancel) in std::mem::take(&mut TIMERS) { let _ = cancel.send(()); }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_clear_timer(id: u64, _: u64) -> u64 {
    if let Some(cancel) = TIMERS.remove(&int_of(id)) { let _ = cancel.send(()); }
    UNIT
}
