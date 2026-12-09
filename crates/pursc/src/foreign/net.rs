//! `Node.Net` (node-net): servers and sockets run on the event loop (pursrt-ext's net.rs); a socket's events and writes are
//! the stream and emitter imports of Node.Stream and Node.EventEmitter.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Node.Net.Server.newServerImpl", "rt_net_new_server", 0),
    rt("Node.Net.Server.listenImpl", "rt_net_listen", 3),
    rt("Node.Net.Server.closeImpl", "rt_net_close", 2),
    rt("Node.Net.Socket.createConnectionImpl", "rt_net_create_connection", 2),
];
