//! `Pursc.HTTP` (pursrt-ext's http.rs). The labels of the request and response records are registered in the
//! registry, so the runtime builds and reads them without a label table.
use super::{rt, Foreign, Fx};
use crate::ir::Op;

pub const EXT: &[Foreign] = &[
    rt("Pursc.HTTP.serveReply", "rt_serve_reply", 2),
    rt("Pursc.HTTP.serveBody", "rt_serve_body", 2),
    rt("Pursc.HTTP.readChunkFx", "rt_read_chunk", 3),
    rt("Pursc.HTTP.Multipart.indexOf", "rt_buffer_index_of", 3),
    rt("Pursc.HTTP.reply", "rt_reply", 2),
    rt("Pursc.HTTP.stream", "rt_stream", 3),
    rt("Pursc.HTTP.write", "rt_write", 2),
    rt("Pursc.HTTP.end", "rt_end", 1),
    rt("Pursc.HTTP.onDrain", "rt_on_drain", 2),
    rt("Pursc.HTTP.acceptWebSocketFx", "rt_accept_websocket", 4),
    rt("Pursc.HTTP.sendText", "rt_ws_send", 2),
    rt("Pursc.HTTP.closeWebSocket", "rt_ws_close", 1),
    rt("Pursc.HTTP.onSocketDrain", "rt_ws_on_drain", 2),
    rt("Pursc.HTTP.Client.fetchTextFx", "rt_fetch_text", 3),
    rt("Pursc.HTTP.Client.fetchFx", "rt_fetch", 6),
    rt("Pursc.HTTP.Client.fetchBytesFx", "rt_fetch_bytes", 6),
    rt("Pursc.HTTP.runAffFx", "rt_run_aff", 2),
    rt("Pursc.HTTP.Client.percentDecodeImpl", "rt_percent_decode", 3),
    rt("Pursc.HTTP.Client.percentEncode", "rt_percent_encode", 1),
    rt("Pursc.HTTP.Static.serveFileFx", "rt_serve_file", 8),
    rt("Pursc.HTTP.Workers.publishFx", "rt_workers_publish", 2),
    rt("Pursc.HTTP.Workers.subscribeFx", "rt_workers_subscribe", 2),
    rt("Pursc.HTTP.Workers.provideFx", "rt_workers_provide", 2),
    rt("Pursc.HTTP.Workers.callFx", "rt_workers_call", 4),
    rt("Pursc.HTTP.Workers.leader", "rt_workers_leader", 1),
    rt("Pursc.HTTP.Wire.putInt", "rt_wire_put_int", 2).consumes(1),
    rt("Pursc.HTTP.Wire.putNumber", "rt_wire_put_number", 2).consumes(1),
    rt("Pursc.HTTP.Wire.putString", "rt_wire_put_string", 2).consumes(1),
    rt("Pursc.HTTP.Wire.getIntImpl", "rt_wire_get_int", 4),
    rt("Pursc.HTTP.Wire.getNumberImpl", "rt_wire_get_number", 4),
    rt("Pursc.HTTP.Wire.getStringImpl", "rt_wire_get_string", 4),
];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Pursc.HTTP.serve" => Op::Serve,
        _ => return None,
    }))
}
