//! `Pursc.HTTP`: the synchronous and Aff servers, and the pooled `fetchText` client (pursrt-ext's http.rs). The
//! labels of the request and response records are registered in the registry, so the runtime builds and reads them
//! without a label table.
use super::{rt, Foreign, Fx};
use crate::ir::Op;

pub const EXT: &[Foreign] = &[
    rt("Pursc.HTTP.serveAsync", "rt_serve_async", 2),
    rt("Pursc.HTTP.fetchTextFx", "rt_fetch_text", 3),
    rt("Pursc.HTTP.fetchFx", "rt_fetch", 6),
    rt("Pursc.HTTP.runAffFx", "rt_run_aff", 2),
];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Pursc.HTTP.serve" => Op::Serve,
        _ => return None,
    }))
}
