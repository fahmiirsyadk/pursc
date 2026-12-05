//! `Data.Lazy`: `defer` and `force` on the runtime's memoizing cells (lazy.rs).
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Data.Lazy.defer", "rt_lazy_defer", 1),
    rt("Data.Lazy.force", "rt_lazy_force", 1),
    rt("Pursc.Rt.boxFilled", "rt_cycle_candidate", 1),
];
