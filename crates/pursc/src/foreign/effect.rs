//! `Effect`: pure, bind, the loops, and `Console.log`.
use super::Fx;
use crate::lower::Op;

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Effect.pureE" => Op::PureE,
        "Effect.bindE" => Op::BindE,
        "Effect.untilE" => Op::UntilE,
        "Effect.whileE" => Op::WhileE,
        "Effect.forE" => Op::ForE,
        "Effect.Console.log" => Op::Log,
        _ => return None,
    }))
}
