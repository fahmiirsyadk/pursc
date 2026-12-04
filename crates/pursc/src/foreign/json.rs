//! `Data.Argonaut.Core` and `Data.Argonaut.Parser` (`argonaut-core` 7.0.0), represented natively using
//! `NULLISH` for null, `Boolean`, boxed `Number`, `String`, `Array`, and `Foreign.Object` (`OBJ`).
use super::{Ext, Fx};
use crate::corefn::Ex;
use crate::lower::imm;

pub const EXT: &[Ext] = &[
    ("Data.Argonaut.Core.stringify", "rt_json_stringify", 1, false, None),
    ("Data.Argonaut.Core.stringifyWithIndent", "rt_json_stringify_indent", 2, false, None),
    ("Data.Argonaut.Core._caseJson", "rt_json_case", 7, false, None),
    ("Data.Argonaut.Core._compare", "rt_json_compare", 5, false, None),
    ("Data.Argonaut.Parser._jsonParser", "rt_json_parse", 3, false, None),
];

pub fn foreign(k: &str) -> Option<Fx> {
    match k {
        "Data.Argonaut.Core.jsonNull" => Some(Fx::Imm(imm(i32::MIN as i64 - 1))),
        _ => None,
    }
}

pub fn shim(k: &str) -> Option<Ex> {
    let id = || Ex::Abs("x".into(), Box::new(Ex::Var("x".into())));
    match k {
        "Data.Argonaut.Core.fromBoolean"
        | "Data.Argonaut.Core.fromNumber"
        | "Data.Argonaut.Core.fromString"
        | "Data.Argonaut.Core.fromArray"
        | "Data.Argonaut.Core.fromObject" => Some(id()),
        _ => None,
    }
}
