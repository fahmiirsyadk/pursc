//! `Node.Net` (node-net): TCP servers and sockets on the program's event loop, over the halves io.rs keeps. A server
//! accepts until it is closed and emits 'listening' and 'connection'. A socket is a stream whose writes queue to a writer
//! task, and whose reader task emits 'data', then 'end', then 'close', ending its own writes at 'end' as Node does without
//! allowHalfOpen. A client's connect runs on the writer's task, so writes made before 'connect' wait for the connection.
//! `destroy` stops a socket's connect or reader, which then emits only 'close'; a failed connect emits 'error' first.
use super::*;
use crate::buffer::{int_of, new_buf};
use crate::io::{add_socket, drop_socket, socket_halves};
use crate::stream::{close_pipe_writer, emit, emit_args, next_stream_id, register_pipe_writer, stream, stream_id, SOCKET};
use std::collections::BTreeMap;
use std::rc::Rc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::sync::{oneshot, Mutex};

/// Stops a server's accept loop, or a socket's connect and reader, by stream id.
static mut STOPS: BTreeMap<i64, oneshot::Sender<()>> = BTreeMap::new();

type Queue = UnboundedReceiver<Option<Vec<u8>>>;
type Stop = oneshot::Receiver<()>;

unsafe fn stopper(id: i64) -> Stop {
    let (tx, rx) = oneshot::channel();
    STOPS.insert(id, tx);
    rx
}

pub(crate) unsafe fn stop(id: i64) {
    if let Some(tx) = STOPS.remove(&id) { let _ = tx.send(()); }
}

/// The end of a socket: its writes end, it emits 'end' unless it was destroyed, then 'close'.
unsafe fn finish(sock: u64, ended: bool) {
    let id = stream_id(sock);
    STOPS.remove(&id);
    close_pipe_writer(id);
    if ended { emit(sock, b"end") }
    emit(sock, b"close");
}

unsafe fn addr_of(opts: u64) -> String {
    let host = text(field(opts, label::HOST));
    let port = int_of(field(opts, label::PORT));
    let host = if host.is_empty() { "::".to_string() } else { host };
    format!("{host}:{port}")
}

async fn write_loop(mut rx: Queue, w: Rc<Mutex<OwnedWriteHalf>>) {
    while let Some(Some(bytes)) = rx.recv().await {
        if w.lock().await.write_all(&bytes).await.is_err() { break }
    }
    let _ = w.lock().await.shutdown().await;
}

async fn read_loop(sock: Own, r: Rc<Mutex<OwnedReadHalf>>, id: i64, mut stop: Stop) {
    let mut buf = vec![0u8; 65536];
    let ended = loop {
        let n = tokio::select! {
            n = async { r.lock().await.read(&mut buf).await.unwrap_or(0) } => n,
            _ = &mut stop => break false,
        };
        if n == 0 { break true }
        let chunk = Own(unsafe { new_buf(&[&buf[..n]]) });
        unsafe { emit_args(sock.raw(), b"data", &[chunk.raw()]) };
    };
    unsafe {
        finish(sock.raw(), ended);
        drop_socket(id);
    }
}

/// A socket object whose writes queue to a writer task; the queue is returned for that task, and its stop for its reader.
unsafe fn new_socket() -> (Own, Queue, Stop) {
    let (tx, rx) = unbounded_channel();
    let id = register_pipe_writer(tx);
    (Own(stream(SOCKET, b"", id)), rx, stopper(id))
}

/// Starts the writer of `s` on `rx`, and returns its id and read half for the reader.
unsafe fn attach(s: TcpStream, rx: Queue) -> (i64, Rc<Mutex<OwnedReadHalf>>) {
    let id = add_socket(s);
    let (r, w) = socket_halves(id).expect("socket");
    spawn(write_loop(rx, w));
    (id, r)
}

unsafe fn accept(server: &Own, s: TcpStream) {
    let (sock, rx, stop) = new_socket();
    let (id, r) = attach(s, rx);
    emit_args(server.raw(), b"connection", &[sock.raw()]);
    spawn(read_loop(Own::share(sock.raw()), r, id, stop));
}

crate::effect_fn!(rt_net_new_server, net_new_server_code() {
    stream(0, b"", next_stream_id())
});

/// `listen server { port, host }`: binds, emits 'listening', then accepts until `close` cancels it.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_net_listen(server: u64, opts: u64, _: u64) -> u64 {
    let id = stream_id(server);
    let addr = addr_of(opts);
    let mut cancelled = stopper(id);
    let server = Own::share(server);
    spawn(async move {
        let Ok(listener) = TcpListener::bind(&addr).await else { return };
        unsafe { emit(server.raw(), b"listening") };
        loop {
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((s, _)) => unsafe { accept(&server, s) },
                    Err(_) => break,
                },
                _ = &mut cancelled => break,
            }
        }
        unsafe {
            STOPS.remove(&id);
            emit(server.raw(), b"close");
        }
    });
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_net_close(server: u64, _: u64) -> u64 {
    stop(stream_id(server));
    UNIT
}

/// `createConnection { port, host }`: returns the socket at once, and connects on its writer's task.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_net_create_connection(opts: u64, _: u64) -> u64 {
    let addr = addr_of(opts);
    let (sock, rx, mut stop) = new_socket();
    let task = Own::share(sock.raw());
    spawn(async move {
        let connected = tokio::select! {
            c = TcpStream::connect(&addr) => c,
            _ = &mut stop => return unsafe { finish(task.raw(), false) },
        };
        match connected {
            Ok(s) => unsafe {
                let (id, r) = attach(s, rx);
                emit(task.raw(), b"connect");
                spawn(read_loop(task, r, id, stop));
            },
            Err(e) => unsafe {
                let err = Own(err_cell(&format!("connect {addr}: {e}")));
                emit_args(task.raw(), b"error", &[err.raw()]);
                finish(task.raw(), false);
            },
        }
    });
    sock.into_raw()
}
