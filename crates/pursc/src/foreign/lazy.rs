//! `Data.Lazy`: `defer` and `force` on the runtime's memoizing cells (lazy.rs).
use super::Ext;

pub const EXT: &[Ext] = &[
    ("Data.Lazy.defer", "rt_lazy_defer", 1, false, None),
    ("Data.Lazy.force", "rt_lazy_force", 1, false, None),
];
