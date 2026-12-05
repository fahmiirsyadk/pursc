//! `Effect.Aff` on the runtime's fiber loop (aff.rs), with the exceptions and `Partial` that go with it.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Effect.Aff._pure", "rt_aff_pure", 1),
    rt("Effect.Aff._throwError", "rt_aff_throw", 1),
    rt("Effect.Aff._catchError", "rt_aff_catch", 2),
    rt("Effect.Aff._bind", "rt_aff_bind", 2),
    rt("Effect.Aff._map", "rt_aff_map", 2),
    rt("Effect.Aff._fork", "rt_aff_fork", 2),
    rt("Effect.Aff._liftEffect", "rt_aff_sync", 1),
    rt("Effect.Aff.makeAff", "rt_aff_async", 1),
    rt("Effect.Aff.generalBracket", "rt_aff_bracket", 3),
    rt("Effect.Aff._makeFiber", "rt_make_fiber", 2),
    rt("Effect.Aff._makeSupervisedFiber", "rt_make_supervised", 2),
    rt("Effect.Aff._killAll", "rt_kill_all", 3),
    rt("Effect.Aff._parAffMap", "rt_par_map", 2),
    rt("Effect.Aff._parAffApply", "rt_par_apply", 2),
    rt("Effect.Aff._parAffAlt", "rt_par_alt", 2),
    rt("Effect.Aff._sequential", "rt_aff_seq", 1),
    rt("Effect.Aff._delay", "rt_aff_delay", 2),
    rt("Partial.Unsafe._unsafePartial", "rt_unsafe_partial", 1),
    rt("Partial._crashWith", "rt_crash_with", 1),
    rt("Effect.Exception.error", "rt_error", 1),
    rt("Effect.Exception.message", "rt_message", 1),
];
