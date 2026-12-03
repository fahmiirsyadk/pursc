//! `Effect.Aff` on the runtime's fiber loop (aff.rs), with the exceptions and `Partial` that go with it.
use super::Ext;

/// Labels that the runtime reads, registered first so that they have fixed numbers: the Fiber record's fields
/// `run`, `kill`, `join`, `isSuspended`, then BracketConditions' `killed`, `failed`, `completed`.
pub const LABELS: [&str; 7] = ["run", "kill", "join", "isSuspended", "killed", "failed", "completed"];

/// Fixed labels of the `Supervised` record that `_makeSupervisedFiber` builds.
pub const FIXED: [(&str, i64); 2] = [("fiber", 46), ("supervisor", 47)];

pub const EXT: &[Ext] = &[
    ("Effect.Aff._pure", "rt_aff_pure", 1, false),
    ("Effect.Aff._throwError", "rt_aff_throw", 1, false),
    ("Effect.Aff._catchError", "rt_aff_catch", 2, false),
    ("Effect.Aff._bind", "rt_aff_bind", 2, false),
    ("Effect.Aff._map", "rt_aff_map", 2, false),
    ("Effect.Aff._fork", "rt_aff_fork", 2, false),
    ("Effect.Aff._liftEffect", "rt_aff_sync", 1, false),
    ("Effect.Aff.makeAff", "rt_aff_async", 1, false),
    ("Effect.Aff.generalBracket", "rt_aff_bracket", 3, false),
    ("Effect.Aff._makeFiber", "rt_make_fiber", 2, false),
    ("Effect.Aff._makeSupervisedFiber", "rt_make_supervised", 2, false),
    ("Effect.Aff._killAll", "rt_kill_all", 3, false),
    ("Effect.Aff._parAffMap", "rt_par_map", 2, false),
    ("Effect.Aff._parAffApply", "rt_par_apply", 2, false),
    ("Effect.Aff._parAffAlt", "rt_par_alt", 2, false),
    ("Effect.Aff._sequential", "rt_aff_seq", 1, false),
    ("Effect.Aff._delay", "rt_aff_delay", 2, false),
    ("Partial.Unsafe._unsafePartial", "rt_unsafe_partial", 1, false),
    ("Partial._crashWith", "rt_crash_with", 1, false),
    ("Effect.Exception.error", "rt_error", 1, false),
    ("Effect.Exception.message", "rt_message", 1, false),
];
