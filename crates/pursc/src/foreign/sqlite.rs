//! `Pursc.SQLite`: bundled SQLite bindings implemented in pursrt-ext's `sqlite.rs`.
use super::{rt, Foreign, Fx};
use crate::ir::NULLISH;

pub const EXT: &[Foreign] = &[
    rt("Pursc.SQLite.openImpl", "rt_sqlite_open", 1),
    rt("Pursc.SQLite.closeImpl", "rt_sqlite_close", 1),
    rt("Pursc.SQLite.execImpl", "rt_sqlite_exec", 3),
    rt("Pursc.SQLite.execBatchImpl", "rt_sqlite_exec_batch", 2),
    rt("Pursc.SQLite.lastInsertRowIdImpl", "rt_sqlite_last_insert_rowid", 1),
    rt("Pursc.SQLite.queryImpl", "rt_sqlite_query", 7),
];

pub fn foreign(k: &str) -> Option<Fx> {
    (k == "Pursc.SQLite.nullParam").then_some(Fx::Imm(NULLISH))
}
