//! Arrays: map, bind, concatenation, equality, order and show.
use super::Fx;
use crate::lower::Op;

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Data.Functor.arrayMap" => Op::ArrMap,
        "Control.Bind.arrayBind" => Op::ArrBind,
        "Data.Semigroup.concatArray" => Op::ArrConcat,
        "Data.Show.showArrayImpl" => Op::ShowArr,
        "Data.Eq.eqArrayImpl" => Op::ArrEq,
        "Data.Ord.ordArrayImpl" => Op::ArrOrd,
        _ => return None,
    }))
}
