//! `Pursc.HTTP`: the synchronous and Aff servers, and the pooled `fetchText` client (pursrt-ext's http.rs).
use super::{Ext, Fx, LIB};
use crate::lower::Op;

/// Labels of the request and response records that `serve` and `fetch` read and write, passed to the runtime
/// after their arguments in this order.
pub const SERVE_LABELS: [&str; 8] = ["method", "path", "query", "body", "status", "headers", "name", "value"];

pub const EXT: &[Ext] = &[
    ("Pursc.HTTP.serveAsync", "rt_serve_async", 2, true, LIB),
    ("Pursc.HTTP.fetchTextFx", "rt_fetch_text", 3, false, LIB),
    ("Pursc.HTTP.fetchFx", "rt_fetch", 6, true, LIB),
    ("Pursc.HTTP.runAffFx", "rt_run_aff", 2, false, None),
];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Pursc.HTTP.serve" => Op::Serve,
        _ => return None,
    }))
}
