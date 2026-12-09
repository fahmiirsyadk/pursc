//! Foreign imports of Prelude and the other packages pursc supports. Each area has a file: `foreign` maps its
//! imports to primitive ops, and `EXT` lists the ones that runtime functions implement, one `Foreign` each. `lookup` chains the
//! areas, and `shim` covers the imports that are plain functions in a curried world.
pub mod aff;
pub mod arraybuffer;
pub mod array;
pub mod bigint;
pub mod buffer;
pub mod core;
pub mod crypto;
pub mod date;
pub mod effect;
pub mod fs;
pub mod http;
pub mod io;
pub mod json;
pub mod lazy;
pub mod net;
pub mod node;
pub mod nullable;
pub mod number;
pub mod object;
pub mod pg;
pub mod record;
pub mod regex;
pub mod sqlite;
pub mod string;
pub mod timer;
pub mod url;

use crate::corefn::Ex;
use crate::ir::Op;

/// A runtime import: the foreign's name, the runtime symbol that implements it, and its arity, with what the call
/// passes after the arguments and what the compiler must know about the symbol. Record labels the runtime reads or
/// builds itself are registered in the registry, never passed.
#[derive(Clone, Copy, Debug)]
pub struct Foreign {
    pub name: &'static str,
    pub sym: &'static str,
    pub arity: usize,
    /// Takes the program's label table after its arguments, to look a label up by name.
    pub table: bool,
    /// The argument it consumes (a record the runtime may update in place).
    pub consumes: Option<usize>,
    /// Reads or builds records whose labels the compiler cannot see, so record fields may not be scalar-replaced.
    pub opaque_record: bool,
}

pub const fn rt(name: &'static str, sym: &'static str, arity: usize) -> Foreign {
    Foreign { name, sym, arity, table: false, consumes: None, opaque_record: false }
}

impl Foreign {
    pub const fn table(self) -> Self { Foreign { table: true, ..self } }
    pub const fn consumes(self, arg: usize) -> Self { Foreign { consumes: Some(arg), ..self } }
    pub const fn opaque_record(self) -> Self { Foreign { opaque_record: true, ..self } }
    /// The parameters of the runtime symbol: the arguments, then the label table.
    pub fn runtime_arity(&self) -> usize { self.arity + usize::from(self.table) }
}

const AREAS: &[&[Foreign]] = &[aff::EXT, array::EXT, crypto::EXT, date::EXT, effect::EXT, http::EXT, io::EXT, json::EXT, lazy::EXT, number::EXT, object::EXT, pg::EXT, record::EXT, regex::EXT, sqlite::EXT, string::EXT, node::EXT, buffer::EXT, nullable::EXT, fs::EXT, url::EXT, timer::EXT, bigint::EXT, arraybuffer::EXT, net::EXT];

/// Every runtime import, in the order of the runtime's declarations. `Op::Ext` indexes this list.
pub fn exts() -> impl Iterator<Item = &'static Foreign> { AREAS.iter().flat_map(|a| a.iter()) }

pub fn ext(i: usize) -> &'static Foreign { exts().nth(i).expect("runtime import") }

/// What a foreign import compiles to.
#[derive(Clone, Copy, Debug)]
pub enum Fx { Imm(i64), Op(Op) }

/// The foreign imports pursc implements. Any other foreign is a compile error when reachable.
pub fn lookup(k: &str) -> Option<Fx> {
    if let Some(i) = exts().position(|e| e.name == k) { return Some(Fx::Op(Op::Ext(i))) }
    core::foreign(k).or_else(|| number::foreign(k)).or_else(|| string::foreign(k)).or_else(|| array::foreign(k)).or_else(|| effect::foreign(k)).or_else(|| http::foreign(k)).or_else(|| json::foreign(k)).or_else(|| sqlite::foreign(k)).or_else(|| node::foreign(k))
}

pub fn shim(k: &str) -> Option<Ex> { core::shim(k).or_else(|| number::shim(k)).or_else(|| array::shim(k)).or_else(|| string::shim(k)).or_else(|| effect::shim(k)).or_else(|| json::shim(k)) }

/// A library function whose body is a coercion that is wrong for this runtime, replaced by a runtime import.
pub fn rebind(k: &str) -> Option<Ex> { object::rebind(k).or_else(|| effect::rebind(k)) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn no_duplicate_foreign_names() {
        let mut seen = HashSet::new();
        for e in exts() {
            assert!(seen.insert(e.name), "duplicate foreign entry {}", e.name);
        }
    }

    #[test]
    fn foreign_specs_valid() {
        for e in exts() {
            assert!(!e.name.is_empty() && e.name.contains('.'), "bad foreign name: {}", e.name);
            assert!(e.sym.starts_with("rt_"), "bad runtime symbol {} for {}", e.sym, e.name);
            assert!(e.consumes.is_none_or(|i| i < e.arity), "bad consumes index on {}", e.name);
        }
    }
}
