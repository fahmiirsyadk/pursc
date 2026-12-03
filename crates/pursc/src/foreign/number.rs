//! Int arithmetic, comparisons and show, and the Number instances, Math and Int conversions. The Int comparisons
//! are specializations of the generic ones, which compute an `Ordering` and branch on it; these sit in every hot
//! loop. Number values are boxed f64 cells (see the runtime's `number.rs`), so every Number op is a runtime call.
use super::{Ext, Fx};
use crate::corefn::{Ex, Lit};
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

/// Foreign imports that are constants: a Number literal, so they are static data.
pub fn shim(k: &str) -> Option<Ex> {
    Some(Ex::Lit(Lit::Num(match k {
        "Data.Number.nan" => f64::NAN,
        "Data.Number.infinity" => f64::INFINITY,
        _ => return None,
    })))
}

/// Number and Int foreigns that the runtime implements (`crates/pursrt/src/number.rs`).
pub const EXT: &[Ext] = &[
    ("Data.EuclideanRing.intDegree", "rt_int_degree", 1, false, None),
    ("Test.QuickCheck.Gen.float32ToInt32", "rt_float32_to_int32", 1, false, None),
    ("Data.Semiring.numAdd", "rt_num_add", 2, false, None),
    ("Data.Semiring.numMul", "rt_num_mul", 2, false, None),
    ("Data.Ring.numSub", "rt_num_sub", 2, false, None),
    ("Data.EuclideanRing.numDiv", "rt_num_div", 2, false, None),
    ("Data.Ord.lessThan<Data.Ord.ordNumber>", "rt_num_lt", 2, false, None),
    ("Data.Ord.greaterThan<Data.Ord.ordNumber>", "rt_num_gt", 2, false, None),
    ("Data.Ord.lessThanOrEq<Data.Ord.ordNumber>", "rt_num_le", 2, false, None),
    ("Data.Ord.greaterThanOrEq<Data.Ord.ordNumber>", "rt_num_ge", 2, false, None),
    ("Data.Eq.eqNumberImpl", "rt_num_eq", 2, false, None),
    ("Data.Ord.ordNumberImpl", "rt_num_ord", 5, false, None),
    ("Data.Show.showNumberImpl", "rt_show_num", 1, false, None),
    ("Effect.Random.random", "rt_random", 1, false, None),
    ("Data.Number.isNaN", "rt_num_is_nan", 1, false, None),
    ("Data.Number.isFinite", "rt_num_is_finite", 1, false, None),
    ("Data.Number.fromStringImpl", "rt_num_from_string", 4, false, None),
    ("Data.Number.abs", "rt_num_abs", 1, false, None),
    ("Data.Number.acos", "rt_num_acos", 1, false, None),
    ("Data.Number.asin", "rt_num_asin", 1, false, None),
    ("Data.Number.atan", "rt_num_atan", 1, false, None),
    ("Data.Number.atan2", "rt_num_atan2", 2, false, None),
    ("Data.Number.ceil", "rt_num_ceil", 1, false, None),
    ("Data.Number.cos", "rt_num_cos", 1, false, None),
    ("Data.Number.exp", "rt_num_exp", 1, false, None),
    ("Data.Number.floor", "rt_num_floor", 1, false, None),
    ("Data.Number.log", "rt_num_log", 1, false, None),
    ("Data.Number.max", "rt_num_max", 2, false, None),
    ("Data.Number.min", "rt_num_min", 2, false, None),
    ("Data.Number.pow", "rt_num_pow", 2, false, None),
    ("Data.Number.remainder", "rt_num_remainder", 2, false, None),
    ("Data.Number.round", "rt_num_round", 1, false, None),
    ("Data.Number.sign", "rt_num_sign", 1, false, None),
    ("Data.Number.sin", "rt_num_sin", 1, false, None),
    ("Data.Number.sqrt", "rt_num_sqrt", 1, false, None),
    ("Data.Number.tan", "rt_num_tan", 1, false, None),
    ("Data.Number.trunc", "rt_num_trunc", 1, false, None),
    ("Data.Int.toNumber", "rt_int_to_num", 1, false, None),
    ("Data.Int.fromNumberImpl", "rt_int_from_num", 3, false, None),
    ("Data.Int.fromStringAsImpl", "rt_int_from_string", 4, false, None),
    ("Data.Int.toStringAs", "rt_int_to_string_as", 2, false, None),
    ("Data.Int.quot", "rt_int_quot", 2, false, None),
    ("Data.Int.rem", "rt_int_rem", 2, false, None),
    ("Data.Int.pow", "rt_int_pow", 2, false, None),
    ("Data.Int.Bits.and", "rt_bits_and", 2, false, None),
    ("Data.Int.Bits.or", "rt_bits_or", 2, false, None),
    ("Data.Int.Bits.xor", "rt_bits_xor", 2, false, None),
    ("Data.Int.Bits.shl", "rt_bits_shl", 2, false, None),
    ("Data.Int.Bits.shr", "rt_bits_shr", 2, false, None),
    ("Data.Int.Bits.zshr", "rt_bits_zshr", 2, false, None),
    ("Data.Int.Bits.complement", "rt_bits_complement", 1, false, None),
    ("Test.Main.testNumberShow", "rt_test_number_show", 1, false, None),
    ("Data.Number.Format.toPrecisionNative", "rt_num_to_precision", 2, false, None),
    ("Data.Number.Format.toFixedNative", "rt_num_to_fixed", 2, false, None),
    ("Data.Number.Format.toExponentialNative", "rt_num_to_exponential", 2, false, None),
    ("Data.Number.Format.toString", "rt_num_to_string", 1, false, None),
];
