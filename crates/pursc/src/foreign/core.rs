//! Booleans, unit, and the coercions and uncurried wrappers that are identities once curried.
use super::Fx;
use crate::corefn::Ex;
use crate::lower::{Op, UNIT};

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Prim.undefined" | "Data.Unit.unit" => return Some(Fx::Imm(UNIT)),
        "Data.HeytingAlgebra.boolConj" => Op::And,
        "Data.HeytingAlgebra.boolDisj" => Op::Or,
        "Data.HeytingAlgebra.boolNot" => Op::Not,
        "Data.Eq.eqBooleanImpl" => Op::Eq,
        "Data.Ord.ordBooleanImpl" => Op::OrdInt,
        _ => return None,
    }))
}

/// Foreign imports that are plain functions in a curried world: uncurried functions are curried ones, and
/// coercions are the identity. They become declarations, so they are inlined like any small function.
pub fn shim(k: &str) -> Option<Ex> {
    let lam = |x: &str, b: Ex| Ex::Abs(x.into(), Box::new(b));
    let id = || lam("x", Ex::Var("x".into()));
    let (m, f) = k.rsplit_once('.')?;
    match (m, f) {
        ("Data.Function.Uncurried", "runFn0") => Some(lam("f", Ex::App(Box::new(Ex::Var("f".into())), Box::new(Ex::Raw(UNIT))))),
        ("Data.Function.Uncurried", f) if f.starts_with("mkFn") || f.starts_with("runFn") => Some(id()),
        ("Effect.Uncurried", f) if f.starts_with("runEffectFn") || f.starts_with("mkEffectFn") => Some(id()),
        (_, "unsafeCoerce") => Some(id()),
        _ => None,
    }
}
