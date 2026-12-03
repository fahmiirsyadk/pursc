//! Char and strings. A Char is a code unit, an Int immediate. Strings are JavaScript strings of UTF-16 units, held
//! one-byte or two-byte by the runtime (pursrt/src/string.rs). Eq, Ord and Show of Char and String, the
//! Data.String.CodeUnits, CodePoints, Common and Unsafe modules, and the Char foreigns of Bounded and Enum.
use super::{Ext, Fx};
use crate::corefn::Ex;
use crate::lower::{imm, Op};

/// Labels of the record `splitAt` returns, numbered after the Aff and array labels (the runtime reads them by these numbers).
pub const LABELS: [&str; 2] = ["before", "after"];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Data.Eq.eqStringImpl" => Op::SEq,
        "Data.Eq.eqCharImpl" => Op::Eq,
        "Data.Ord.ordStringImpl" => Op::OrdStr,
        "Data.Ord.ordCharImpl" => Op::OrdInt,
        "Data.Semigroup.concatString" => Op::SAppend,
        "Data.Show.showStringImpl" => Op::ShowStr,
        "Data.Bounded.topChar" => return Some(Fx::Imm(imm(0xFFFF))),
        "Data.Bounded.bottomChar" => return Some(Fx::Imm(imm(0))),
        _ => return None,
    }))
}

pub const EXT: &[Ext] = &[
    ("Data.Show.showCharImpl", "rt_show_char", 1, false, None),
    ("Data.Enum.fromCharCode", "rt_char_from_code", 1, false, None),
    ("Data.String.CodeUnits.singleton", "rt_str_singleton", 1, false, None),
    ("Data.String.CodeUnits.fromCharArray", "rt_str_from_chars", 1, false, None),
    ("Data.String.CodeUnits.toCharArray", "rt_str_to_chars", 1, false, None),
    ("Data.String.CodeUnits.length", "rt_str_length", 1, false, None),
    ("Data.String.CodeUnits.countPrefix", "rt_str_count_prefix", 2, false, None),
    ("Data.String.CodeUnits._charAt", "rt_str_char_at", 4, false, None),
    ("Data.String.CodeUnits._toChar", "rt_str_to_char", 3, false, None),
    ("Data.String.CodeUnits._indexOf", "rt_str_index_of", 4, false, None),
    ("Data.String.CodeUnits._indexOfStartingAt", "rt_str_index_of_from", 5, false, None),
    ("Data.String.CodeUnits._lastIndexOf", "rt_str_last_index_of", 4, false, None),
    ("Data.String.CodeUnits._lastIndexOfStartingAt", "rt_str_last_index_of_from", 5, false, None),
    ("Data.String.CodeUnits.take", "rt_str_take", 2, false, None),
    ("Data.String.CodeUnits.drop", "rt_str_drop", 2, false, None),
    ("Data.String.CodeUnits.slice", "rt_str_slice", 3, false, None),
    ("Data.String.CodeUnits.splitAt", "rt_str_split_at", 2, false, None),
    ("Data.String.Unsafe.charAt", "rt_str_unsafe_char_at", 2, false, None),
    ("Data.String.Unsafe.char", "rt_str_unsafe_char", 1, false, None),
    ("Data.String.CodePoints._singleton", "rt_str_from_code_point", 2, false, None),
    ("Data.String.CodePoints._fromCodePointArray", "rt_str_from_code_points", 2, false, None),
    ("Data.String.CodePoints._toCodePointArray", "rt_str_to_code_points", 3, false, None),
    ("Data.String.CodePoints._codePointAt", "rt_str_code_point_at", 6, false, None),
    ("Data.String.CodePoints._take", "rt_str_take_code_points", 3, false, None),
    ("Data.String.CodePoints._unsafeCodePointAt0", "rt_str_code_point_at0", 2, false, None),
    ("Data.String.CodePoints._countPrefix", "rt_str_count_code_points", 4, false, None),
    ("Data.String.Common._localeCompare", "rt_locale_compare", 5, false, None),
    ("Data.String.Common.replace", "rt_str_replace", 3, false, None),
    ("Data.String.Common.replaceAll", "rt_str_replace_all", 3, false, None),
    ("Data.String.Common.split", "rt_str_split", 2, false, None),
    ("Data.String.Common.toLower", "rt_str_to_lower", 1, false, None),
    ("Data.String.Common.toUpper", "rt_str_to_upper", 1, false, None),
    ("Data.String.Common.trim", "rt_str_trim", 1, false, None),
    ("Data.String.Common.joinWith", "rt_str_join_with", 2, false, None),
];

/// `toCharCode` is the identity on a Char, which is already its code unit.
pub fn shim(k: &str) -> Option<Ex> {
    (k == "Data.Enum.toCharCode").then(|| Ex::Abs("x".into(), Box::new(Ex::Var("x".into()))))
}
