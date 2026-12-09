//! `Pursc.IO`: the native IO surface, which is not shaped like Node's. Every call takes its result callback and its
//! error callback, and runs on the event loop: a file or pipe operation on a blocking task, a socket on tokio. The
//! `Aff` wrappers are `Pursc.IO`'s PureScript half. Errors reach the callback as a message, so the wrapper raises them
//! in `Aff`'s error channel, where nothing unwinds and nothing leaks.
use super::*;
use crate::buffer::int_of;
use crate::fs::{out_cell, path_of, Out};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::rc::Rc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

struct Sock {
    r: Rc<Mutex<OwnedReadHalf>>,
    w: Rc<Mutex<OwnedWriteHalf>>,
}

/// Sockets, listeners, and active task cancelers live here.
static mut SOCKETS: BTreeMap<i64, Sock> = BTreeMap::new();
static mut LISTENERS: BTreeMap<i64, Rc<TcpListener>> = BTreeMap::new();
static mut CANCELERS: BTreeMap<i64, tokio::sync::oneshot::Sender<()>> = BTreeMap::new();
static mut NEXT_ID: i64 = 0;

extern "C-unwind" fn cancel_io_code(f: u64, _: u64) -> u64 {
    unsafe {
        let cid = int_of(cap(f, 0));
        if let Some(tx) = CANCELERS.remove(&cid) {
            let _ = tx.send(());
        }
        UNIT
    }
}

unsafe fn next_id() -> i64 {
    NEXT_ID += 1;
    NEXT_ID
}

/// Keeps `s` as a socket and returns its id, for the io operations and for Node.Net.
pub(crate) unsafe fn add_socket(s: TcpStream) -> i64 {
    let (r, w) = s.into_split();
    let id = next_id();
    SOCKETS.insert(id, Sock { r: Rc::new(Mutex::new(r)), w: Rc::new(Mutex::new(w)) });
    id
}

/// The read and write halves of socket `id`, or none once it is dropped.
pub(crate) unsafe fn socket_halves(id: i64) -> Option<(Rc<Mutex<OwnedReadHalf>>, Rc<Mutex<OwnedWriteHalf>>)> {
    SOCKETS.get(&id).map(|s| (s.r.clone(), s.w.clone()))
}

pub(crate) unsafe fn drop_socket(id: i64) { SOCKETS.remove(&id); }

unsafe fn text_of(v: u64) -> String { String::from_utf8_lossy(&utf8(v)).into_owned() }

/// Runs a file or pipe operation on a blocking task, so the event loop is free while it waits for the disk.
async fn blocking(f: impl FnOnce() -> Result<Out, String> + Send + 'static) -> Result<Out, String> {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r,
        Err(_) => Err("the IO task did not finish".to_string()),
    }
}

/// An IO foreign: `$name(args..., ok, err)` returns an Effect that runs `$body` on the event loop, calls `ok` with
/// its value or `err` with the failure message, and returns a canceler Effect.
macro_rules! io_fn {
    ($name:ident, $code:ident() $body:expr) => {
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name(ok: u64, err: u64) -> u64 { effect($code, &[ok, err]) }

        extern "C-unwind" fn $code(f: u64, _: u64) -> u64 {
            unsafe {
                let (ok, err) = (Own::share(cap(f, 0)), Own::share(cap(f, 1)));
                let cid = next_id();
                let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                CANCELERS.insert(cid, tx);
                spawn(async move {
                    tokio::select! {
                        r = $body => {
                            CANCELERS.remove(&cid);
                            report(ok, err, r);
                        }
                        _ = rx => {}
                    }
                });
                effect(cancel_io_code, &[imm(cid)])
            }
        }
    };
    ($name:ident, $code:ident($($arg:ident),+) $body:expr) => {
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name($($arg: u64,)+ ok: u64, err: u64) -> u64 { effect($code, &[$($arg,)+ ok, err]) }

        extern "C-unwind" fn $code(f: u64, _: u64) -> u64 {
            unsafe {
                let mut _i = 0usize;
                $(let $arg = cap(f, _i); inc($arg); _i += 1;)+
                let (ok, err) = (Own::share(cap(f, _i)), Own::share(cap(f, _i + 1)));
                let cid = next_id();
                let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                CANCELERS.insert(cid, tx);
                spawn(async move {
                    tokio::select! {
                        r = $body => {
                            CANCELERS.remove(&cid);
                            $(dec($arg);)+
                            report(ok, err, r);
                        }
                        _ = rx => {
                            $(dec($arg);)+
                        }
                    }
                });
                effect(cancel_io_code, &[imm(cid)])
            }
        }
    };
}

/// Calls the result callback with the value, or the error callback with the message.
unsafe fn report(ok: Own, err: Own, r: Result<Out, String>) {
    match r {
        Ok(o) => dec(rt_apply(rt_apply(ok.into_raw(), out_cell(o)), UNIT)),
        Err(m) => {
            let s = Own(new_str(&[m.as_bytes()]));
            dec(rt_apply(rt_apply(err.into_raw(), s.into_raw()), UNIT));
        }
    }
}

/// A file operation: its path is copied out of the string first, so the closure holds no PureScript value.
macro_rules! file_op {
    ($p:ident, $body:expr) => {{
        let $p = utf8($p).to_vec();
        blocking(move || $body)
    }};
}

io_fn!(rt_io_read_file, read_file_code(p) file_op!(p, {
    fs::read(path_of(&p)).map(|b| match String::from_utf8(b) {
        Ok(s) => Out::Text(s.into_bytes()),
        Err(e) => Out::Text(String::from_utf8_lossy(e.as_bytes()).into_owned().into_bytes()),
    }).map_err(|e| e.to_string())
}));

io_fn!(rt_io_write_file, write_file_code(p, text) {
    let bytes = utf8(text).to_vec();
    file_op!(p, fs::write(path_of(&p), bytes).map(|_| Out::Unit).map_err(|e| e.to_string()))
});

io_fn!(rt_io_append_file, append_file_code(p, text) {
    let bytes = utf8(text).to_vec();
    file_op!(p, OpenOptions::new().append(true).create(true).open(path_of(&p)).and_then(|mut f| std::io::Write::write_all(&mut f, &bytes)).map(|_| Out::Unit).map_err(|e| e.to_string()))
});

io_fn!(rt_io_list_directory, list_directory_code(p) file_op!(p, {
    let mut names = Vec::new();
    for e in fs::read_dir(path_of(&p)).map_err(|e| e.to_string())? { names.push(e.map_err(|e| e.to_string())?.file_name().into_encoded_bytes()) }
    names.sort();
    Ok(Out::Names(names))
}));

io_fn!(rt_io_create_directory, create_directory_code(p) file_op!(p, fs::create_dir(path_of(&p)).map(|_| Out::Unit).map_err(|e| e.to_string())));

io_fn!(rt_io_create_directory_recursive, create_directory_recursive_code(p) file_op!(p, fs::create_dir_all(path_of(&p)).map(|_| Out::Unit).map_err(|e| e.to_string())));

io_fn!(rt_io_remove_file, remove_file_code(p) file_op!(p, fs::remove_file(path_of(&p)).map(|_| Out::Unit).map_err(|e| e.to_string())));

io_fn!(rt_io_remove_directory, remove_directory_code(p) file_op!(p, fs::remove_dir(path_of(&p)).map(|_| Out::Unit).map_err(|e| e.to_string())));

io_fn!(rt_io_rename, rename_code(from, to) {
    let (from, to) = (utf8(from).to_vec(), utf8(to).to_vec());
    blocking(move || fs::rename(path_of(&from), path_of(&to)).map(|_| Out::Unit).map_err(|e| e.to_string()))
});

io_fn!(rt_io_exists, exists_code(p) file_op!(p, Ok(Out::Bool(fs::metadata(path_of(&p)).is_ok()))));

io_fn!(rt_io_write_stdout, write_stdout_code(text) {
    let bytes = utf8(text).to_vec();
    blocking(move || write_fd(1, &bytes))
});

io_fn!(rt_io_write_stderr, write_stderr_code(text) {
    let bytes = utf8(text).to_vec();
    blocking(move || write_fd(2, &bytes))
});

io_fn!(rt_io_read_stdin, read_stdin_code() blocking(|| read_fd(0).map(Out::Text)));

/// All of `fd` until the end of its input, as stdin is read.
fn read_fd(fd: i32) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n < 0 { return Err(std::io::Error::last_os_error().to_string()) }
        if n == 0 { return Ok(all) }
        all.extend_from_slice(&buf[..n as usize]);
    }
}

fn write_fd(fd: i32, bytes: &[u8]) -> Result<Out, String> {
    let mut done = 0;
    while done < bytes.len() {
        let n = unsafe { libc::write(fd, bytes[done..].as_ptr() as *const libc::c_void, bytes.len() - done) };
        if n <= 0 { return Err(std::io::Error::last_os_error().to_string()) }
        done += n as usize;
    }
    Ok(Out::Unit)
}

io_fn!(rt_io_connect, connect_code(host, port) {
    let addr = format!("{}:{}", text_of(host), int_of(port));
    async move {
        match TcpStream::connect(&addr).await {
            Ok(s) => Ok(Out::Int(add_socket(s))),
            Err(e) => Err(e.to_string()),
        }
    }
});

io_fn!(rt_io_send, send_code(sock, text) {
    let bytes = utf8(text).to_vec();
    let w = SOCKETS.get(&int_of(sock)).map(|s| s.w.clone());
    async move {
        match w {
            None => Err("socket is closed".to_string()),
            Some(w) => w.lock().await.write_all(&bytes).await.map(|_| Out::Unit).map_err(|e| e.to_string()),
        }
    }
});

io_fn!(rt_io_receive, receive_code(sock, size) {
    let mut buf = vec![0u8; int_of(size).max(0) as usize];
    let r = SOCKETS.get(&int_of(sock)).map(|s| s.r.clone());
    async move {
        match r {
            None => Err("socket is closed".to_string()),
            Some(r) => match r.lock().await.read(&mut buf).await {
                Ok(n) => { buf.truncate(n); Ok(Out::Text(buf)) }
                Err(e) => Err(e.to_string()),
            },
        }
    }
});

io_fn!(rt_io_close, close_code(sock) {
    async move {
        match SOCKETS.remove(&int_of(sock)) {
            None => Err("socket is closed".to_string()),
            Some(s) => { drop(s); Ok(Out::Unit) }
        }
    }
});

io_fn!(rt_io_listen, listen_code(port) {
    async move {
        match TcpListener::bind(format!("127.0.0.1:{}", int_of(port))).await {
            Ok(l) => { let id = next_id(); LISTENERS.insert(id, Rc::new(l)); Ok(Out::Int(id)) }
            Err(e) => Err(e.to_string()),
        }
    }
});

io_fn!(rt_io_listener_port, listener_port_code(listener) {
    let l = LISTENERS.get(&int_of(listener)).cloned();
    async move {
        match l {
            None => Err("listener is closed".to_string()),
            Some(l) => l.local_addr().map(|a| Out::Int(a.port() as i64)).map_err(|e| e.to_string()),
        }
    }
});

io_fn!(rt_io_accept, accept_code(listener) {
    let l = LISTENERS.get(&int_of(listener)).cloned();
    async move {
        match l {
            None => Err("listener is closed".to_string()),
            Some(l) => match l.accept().await {
                Ok((s, _)) => Ok(Out::Int(add_socket(s))),
                Err(e) => Err(e.to_string()),
            },
        }
    }
});

io_fn!(rt_io_close_listener, close_listener_code(listener) {
    async move {
        match LISTENERS.remove(&int_of(listener)) {
            None => Err("listener is closed".to_string()),
            Some(l) => { drop(l); Ok(Out::Unit) }
        }
    }
});
