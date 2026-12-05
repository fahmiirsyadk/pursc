//! `Data.Nullable`, whose null is the immediate pursrt's nullable.rs defines.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Data.Nullable.null", "rt_nullable_null", 0),
    rt("Data.Nullable.notNull", "rt_nullable_not_null", 1),
    rt("Data.Nullable.nullable", "rt_nullable", 3),
];
