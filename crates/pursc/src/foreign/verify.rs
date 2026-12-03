//! `Test.Assert.assertImpl` and `Effect.Console.error`, for the corpus until the assert and console areas merge.
use super::Ext;

pub const EXT: &[Ext] = &[
    ("Test.Assert.assertImpl", "rt_assert", 2, false),
    ("Effect.Console.error", "rt_console_error", 1, false),
];
