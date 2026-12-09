//! `Effect.Timer` (js-timers): the timers run on the event loop (pursrt-ext's timer.rs), and their ids are immediates.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Effect.Timer.setTimeoutImpl", "rt_set_timeout", 3),
    rt("Effect.Timer.clearTimeoutImpl", "rt_clear_timer", 2),
    rt("Effect.Timer.setIntervalImpl", "rt_set_interval", 3),
    rt("Effect.Timer.clearIntervalImpl", "rt_clear_timer", 2),
];
