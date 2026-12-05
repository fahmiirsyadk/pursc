//! `Pursc.HTTP`: the synchronous and Aff servers, and the pooled `fetchText` client (pursrt-ext's http.rs).
use super::{rt, Foreign, Fx};
use crate::ir::Op;

/// Labels of the request and response records that `serve` and `fetch` read and write, passed to the runtime
/// after their arguments in this order.
pub const SERVE_LABELS: [&str; 8] = ["method", "path", "query", "body", "status", "headers", "name", "value"];

pub const EXT: &[Foreign] = &[
    rt("Pursc.HTTP.serveAsync", "rt_serve_async", 2).labels(&SERVE_LABELS),
    rt("Pursc.HTTP.fetchTextFx", "rt_fetch_text", 3),
    rt("Pursc.HTTP.fetchFx", "rt_fetch", 6).labels(&SERVE_LABELS),
    rt("Pursc.HTTP.runAffFx", "rt_run_aff", 2),
];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Pursc.HTTP.serve" => Op::Serve,
        _ => return None,
    }))
}
