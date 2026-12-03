//! Int arithmetic, comparisons and show. The Int comparisons are specializations of the generic ones, which
//! compute an `Ordering` and branch on it; these sit in every hot loop.
use super::Fx;
use crate::lower::{imm, Op};

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Data.Ord.lessThan<Data.Ord.ordInt>" => Op::Lt,
        "Data.Ord.lessThanOrEq<Data.Ord.ordInt>" => Op::Le,
        "Data.Ord.greaterThan<Data.Ord.ordInt>" => Op::Gt,
        "Data.Ord.greaterThanOrEq<Data.Ord.ordInt>" => Op::Ge,
        "Data.Ord.max<Data.Ord.ordInt>" => Op::Max,
        "Data.Ord.min<Data.Ord.ordInt>" => Op::Min,
        "Data.Eq.notEq<Data.Eq.eqInt>" => Op::Ne,
        "Data.Bounded.topInt" => return Some(Fx::Imm(imm(i32::MAX as i64))),
        "Data.Bounded.bottomInt" => return Some(Fx::Imm(imm(i32::MIN as i64))),
        "Data.Semiring.intAdd" => Op::Add,
        "Data.Semiring.intMul" => Op::Mul,
        "Data.Ring.intSub" => Op::Sub,
        "Data.EuclideanRing.intDiv" => Op::Div,
        "Data.EuclideanRing.intMod" => Op::Mod,
        "Data.Eq.eqIntImpl" => Op::Eq,
        "Data.Ord.ordIntImpl" => Op::OrdInt,
        "Data.Show.showIntImpl" => Op::ShowInt,
        _ => return None,
    }))
}
