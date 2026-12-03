//! UTF-8 strings: equality, order, append and show.
use super::Fx;
use crate::lower::Op;

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Data.Eq.eqStringImpl" => Op::SEq,
        "Data.Ord.ordStringImpl" => Op::OrdStr,
        "Data.Semigroup.concatString" => Op::SAppend,
        "Data.Show.showStringImpl" => Op::ShowStr,
        _ => return None,
    }))
}
