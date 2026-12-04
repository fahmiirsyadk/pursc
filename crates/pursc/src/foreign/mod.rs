//! Foreign imports of Prelude and the other packages pursc supports. Each area has a file: `foreign` maps its
//! imports to primitive ops, and `EXT` lists the ones that runtime functions implement. `lookup` chains the
//! areas, and `shim` covers the imports that are plain functions in a curried world.
pub mod aff;
pub mod array;
pub mod buffer;
pub mod core;
pub mod date;
pub mod effect;
pub mod fs;
pub mod http;
pub mod io;
pub mod json;
pub mod lazy;
pub mod node;
pub mod nullable;
pub mod number;
pub mod object;
pub mod record;
pub mod regex;
pub mod string;

use crate::corefn::Ex;
use crate::lower::Op;

/// A runtime import: foreign name, runtime symbol, arity, whether the runtime also takes the labels of the
/// request and response records after its arguments (see `http::SERVE_LABELS`), and the library that provides
/// it. `None` is pursrt, which every program links; a named library is linked only when a program uses it.
pub type Ext = (&'static str, &'static str, usize, bool, Option<&'static str>);

/// The labels an import takes after its arguments, one per label: the request and response labels of a flagged import
/// (`http::SERVE_LABELS`), or the fields of the date record it reads (`date::RECORD_LABELS`).
pub fn labels(i: usize) -> &'static [&'static str] {
    let e = ext(i);
    if e.3 { &http::SERVE_LABELS } else if date::READS_RECORD.contains(&e.0) { date::RECORD_LABELS } else { &[] }
}

/// The library that provides the Node-shaped areas and the native IO surface: `path`, `process`, `buffer`, `fs`,
/// `http` and `Pursc.IO`.
pub const LIB: Option<&'static str> = Some("pursrt-ext");

const AREAS: &[&[Ext]] = &[aff::EXT, array::EXT, date::EXT, effect::EXT, http::EXT, io::EXT, json::EXT, lazy::EXT, number::EXT, object::EXT, record::EXT, regex::EXT, string::EXT, node::EXT, buffer::EXT, nullable::EXT, fs::EXT];

/// The record argument an import consumes, if it does (see `record::CONSUMES`).
pub fn consumed(i: usize) -> Option<usize> { record::CONSUMES.iter().find(|c| c.0 == ext(i).0).map(|c| c.1) }

/// Every runtime import, in the order of the runtime's declarations. `Op::Ext` indexes this list.
pub fn exts() -> impl Iterator<Item = &'static Ext> { AREAS.iter().flat_map(|a| a.iter()) }

pub fn ext(i: usize) -> &'static Ext { exts().nth(i).expect("runtime import") }

/// What a foreign import compiles to.
#[derive(Clone, Copy, Debug)]
pub enum Fx { Imm(i64), Op(Op) }

/// The foreign imports pursc implements. Any other foreign is a compile error when reachable.
pub fn lookup(k: &str) -> Option<Fx> {
    if let Some(i) = exts().position(|e| e.0 == k) { return Some(Fx::Op(Op::Ext(i))) }
    core::foreign(k).or_else(|| number::foreign(k)).or_else(|| string::foreign(k)).or_else(|| array::foreign(k)).or_else(|| effect::foreign(k)).or_else(|| http::foreign(k)).or_else(|| json::foreign(k))
}

pub fn shim(k: &str) -> Option<Ex> { core::shim(k).or_else(|| number::shim(k)).or_else(|| array::shim(k)).or_else(|| string::shim(k)).or_else(|| effect::shim(k)).or_else(|| json::shim(k)) }

/// A library function whose body is a coercion that is wrong for this runtime, replaced by a runtime import.
pub fn rebind(k: &str) -> Option<Ex> { object::rebind(k) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn no_duplicate_foreign_names() {
        let mut seen = HashSet::new();
        for e in exts() {
            assert!(seen.insert(e.0), "duplicate foreign entry {}", e.0);
        }
    }
}
