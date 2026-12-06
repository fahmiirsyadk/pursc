//! `Effect`, `ST`, `Ref`, console, assertions and exceptions. An effect is a closure of `unit`, so a foreign that
//! returns an effect takes `unit` as one more argument: applied to its other arguments it is a closure, and the
//! runtime op runs when that closure is applied to `unit`. The uncurried wrappers and the shims over these ops are
//! expressions, so they are lowered like any other function.
use super::{rt, Foreign, Fx};
use crate::corefn::{Alt, Binder, Body, Ex};
use crate::ir::{Op, UNIT};

pub const EXT: &[Foreign] = &[
    rt("Test.Utils.throwErr", "rt_test_throw_err", 1),
    rt("Effect.foreachE", "rt_foreach_e", 3),
    rt("Control.Monad.ST.Internal.foreach", "rt_foreach_e", 3),
    rt("Effect.Ref._new", "rt_ref_new", 2),
    rt("Control.Monad.ST.Internal.new", "rt_ref_new", 2),
    rt("Effect.Ref.newWithSelf", "rt_ref_new_with_self", 2),
    rt("Effect.Ref.read", "rt_ref_read", 2),
    rt("Control.Monad.ST.Internal.read", "rt_ref_read", 2),
    rt("Effect.Ref.write", "rt_ref_write", 3),
    rt("Control.Monad.ST.Internal.write", "rt_st_write", 3),
    rt("Effect.Console.error", "rt_console_error", 2),
    rt("Effect.Console.warn", "rt_console_error", 2),
    rt("Effect.Console.info", "rt_console_info", 2),
    rt("Effect.Console.debug", "rt_console_info", 2),
    rt("Effect.Console.time", "rt_console_time", 2),
    rt("Effect.Console.timeLog", "rt_console_time_log", 2),
    rt("Effect.Console.timeEnd", "rt_console_time_end", 2),
    rt("Effect.Console.clear", "rt_console_clear", 1),
    rt("Effect.Console.group", "rt_console_group", 2),
    rt("Effect.Console.groupCollapsed", "rt_console_group", 2),
    rt("Effect.Console.groupEnd", "rt_console_group_end", 1),
    rt("Effect.Exception.error", "rt_error", 1),
    rt("Effect.Exception.message", "rt_message", 1),
    rt("Effect.Exception.throwException", "rt_throw_exception", 2),
    rt("Effect.Exception.catchException", "rt_catch_exception", 3),
    rt("Effect.Exception.name", "rt_exception_name", 1),
    rt("Effect.Exception.showErrorImpl", "rt_show_error", 1),
    rt("Effect.Exception.stackImpl", "rt_exception_stack", 3),
    rt("Test.Assert.assertImpl", "rt_assert", 3),
    rt("Test.Assert.checkThrows", "rt_check_throws", 2),
];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Effect.pureE" | "Control.Monad.ST.Internal.pure_" => Op::PureE,
        "Effect.bindE" | "Control.Monad.ST.Internal.bind_" => Op::BindE,
        "Effect.untilE" => Op::UntilE,
        "Effect.whileE" | "Control.Monad.ST.Internal.while" => Op::WhileE,
        "Effect.forE" | "Control.Monad.ST.Internal.for" => Op::ForE,
        "Effect.Console.log" => Op::Log,
        _ => return None,
    }))
}

fn lam(x: &str, b: Ex) -> Ex { Ex::Abs(x.into(), Box::new(b)) }

fn var(x: &str) -> Ex { Ex::Var(x.into()) }

fn app(f: Ex, x: Ex) -> Ex { Ex::App(Box::new(f), Box::new(x)) }

fn unit() -> Ex { Ex::Raw(UNIT) }

/// `mkEffectFnN` and `runEffectFnN` (and the ST pair) over curried functions: a wrapper runs the curried
/// function on all its arguments, and the run form returns the effect that does so.
fn uncurried(f: &str, tag: &str) -> Option<Ex> {
    let (mk, n) = match f.strip_prefix("mk") {
        Some(r) => (true, r.strip_prefix(tag)?),
        None => (false, f.strip_prefix("run")?.strip_prefix(tag)?),
    };
    let n: usize = n.parse().ok()?;
    let args: Vec<String> = (1..=n).map(|i| format!("a{i}")).collect();
    let call = args.iter().fold(var("f"), |h, a| app(h, var(a)));
    let mut body = if mk { app(call, unit()) } else { lam("u", call) };
    for a in args.iter().rev() { body = lam(a, body) }
    Some(lam("f", body))
}

/// `modifyImpl f ref`: the new state is written and the result returned, as in Effect.Ref.js.
fn modify() -> Ex {
    let read = app(app(Ex::Global("Effect.Ref.read".into()), var("ref")), var("u"));
    let t = app(var("f"), read);
    let w = app(app(app(Ex::Global("Effect.Ref.write".into()), Ex::Accessor("state".into(), Box::new(var("t")))), var("ref")), var("u"));
    let body = Ex::Let(vec![("t".into(), t, false), ("w".into(), w, false)], Box::new(Ex::Accessor("value".into(), Box::new(var("t")))));
    lam("f", lam("ref", lam("u", body)))
}

pub fn shim(k: &str) -> Option<Ex> {
    let (m, f) = k.rsplit_once('.')?;
    match (m, f) {
        ("Effect.Unsafe", "unsafePerformEffect") | ("Control.Monad.ST.Internal", "run") => Some(lam("f", app(var("f"), unit()))),
        ("Control.Monad.ST.Internal", "map_") => Some(lam("f", lam("a", lam("u", app(var("f"), app(var("a"), var("u"))))))),
        ("Effect.Uncurried", f) => uncurried(f, "EffectFn"),
        ("Control.Monad.ST.Uncurried", f) if f.starts_with("mk") => uncurried(f, "STFn"),
        ("Effect.Ref" | "Control.Monad.ST.Internal", "modifyImpl") => Some(modify()),
        _ => None,
    }
}

/// Replaces `monadRecEffect.tailRecM` with a direct native tail-recursive loop so running
/// `tailRecM` never allocates a mutable `Ref` or invokes `untilE` / closures per step.
pub fn tail_rec_body(f: Ex, is_effect: bool, n: usize) -> Ex {
    let go = format!("$tr_go{n}");
    let x = format!("$tr_x{n}");
    let y = format!("$tr_y{n}");
    let z = format!("$tr_z{n}");
    let w = format!("$tr_w{n}");
    let f_app = if is_effect { app(app(f, var(&x)), var(&w)) } else { app(f, var(&x)) };
    let go_next = if is_effect { app(app(var(&go), var(&y)), var(&w)) } else { app(var(&go), var(&y)) };
    let step = Ex::Case(
        vec![f_app],
        vec![
            Alt {
                binders: vec![Binder::Ctor("Control.Monad.Rec.Class.Loop".into(), vec![Binder::Var(y)])],
                body: Body::Plain(go_next),
            },
            Alt {
                binders: vec![Binder::Ctor("Control.Monad.Rec.Class.Done".into(), vec![Binder::Var(z.clone())])],
                body: Body::Plain(var(&z)),
            },
        ],
    );
    let go_fn = if is_effect { lam(&x, lam(&w, step)) } else { lam(&x, step) };
    go_fn
}

pub fn rebind(k: &str) -> Option<Ex> {
    if k != "Control.Monad.Rec.Class.monadRecEffect$tailRecM" {
        return None;
    }
    let body = Ex::Let(
        vec![("$tr_go0".into(), tail_rec_body(var("$tr_f0"), true, 0), true)],
        Box::new(app(app(var("$tr_go0"), var("$tr_a0")), var("$tr_u0"))),
    );
    Some(lam("$tr_f0", lam("$tr_a0", lam("$tr_u0", body))))
}
