//! `Pursc.HTTP`: an HTTP/1 and HTTP/2 server on hyper, on the program's event loop (the core runtime's aff.rs). `serve` answers synchronously
//! from its handler's effect. `serveReply` hands the handler the request's `Reply`, and the connection waits on a
//! oneshot until the handler answers, which can be after it awaits. Only the program's thread touches
//! PureScript values: a request is read off the socket, turned into a record and handled there, and its response is
//! copied out before the connection task awaits again. With `PURSC_WORKERS` > 1 the program runs as that many such
//! servers, one per process, each with its own heap.
use super::*;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Frame, Incoming};
use hyper::upgrade::OnUpgrade;
use hyper::client::conn::http1 as client;
use hyper::header::{CONNECTION, HOST};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode, Version};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper::server::conn::{http1, http2};
use socket2::{Domain, Socket, Type};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::io::{self, BufReader};
use std::net::{SocketAddr, TcpListener as StdListener};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{oneshot, Notify};
use tokio::task::spawn_local;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::{handshake::derive_accept_key, protocol::{Role, WebSocketConfig}, Message};
use tokio_tungstenite::WebSocketStream;

const MAX_WORKERS: usize = 64;
/// Pids of the forked workers, zeroed once reaped, so the signal handler only signals live workers.
static KIDS: [AtomicI32; MAX_WORKERS] = [const { AtomicI32::new(0) }; MAX_WORKERS];
static STOPPING: AtomicBool = AtomicBool::new(false);

pub(crate) type Headers = Vec<(Vec<u8>, Vec<u8>)>;

/// Status, headers and body of a response.
pub(crate) type Out = (u16, Headers, Vec<u8>);

enum Reply {
    Whole(Out),
    Stream(u16, Headers, i64, Rc<RefCell<Outbox<Bytes>>>),
    WebSocket([Own; 3]),
}

type ResBody = http_body_util::Either<Full<Bytes>, Chunks>;

struct Chunks(i64, Rc<RefCell<Outbox<Bytes>>>);

impl Body for Chunks {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        self.1.borrow_mut().poll_pop(cx).map(|chunk| match chunk {
            Ok(chunk) => chunk.map(|b| Ok(Frame::data(b))),
            Err(Overflow) => Some(Err(io::Error::other("the client fell PURSC_SEND_BUFFER bytes behind"))),
        })
    }
}

impl Drop for Chunks {
    fn drop(&mut self) {
        self.1.borrow_mut().close();
        unsafe { WRITERS.remove(&self.0); }
    }
}

/// Unsent output of a streamed body or WebSocket. Overflowing `PURSC_SEND_BUFFER` drops the connection.
struct Outbox<T> {
    queue: VecDeque<(T, usize)>,
    bytes: usize,
    ended: bool,
    closed: bool,
    overflow: bool,
    waker: Option<Waker>,
    drained: Vec<Own>,
    abort: Option<Rc<Notify>>,
}

struct Overflow;

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default)
}

fn env_timeout_ms(name: &str, default_ms: u64) -> Option<Duration> {
    let ms = env_u64(name, default_ms);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// The certificates of a PEM file, at least one.
pub(crate) fn read_certs(path: &str) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read '{path}': {e}"))?;
    let certs: Vec<_> = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("invalid TLS certificate '{path}': {e}"))?;
    if certs.is_empty() {
        return Err(format!("no certificates found in '{path}'"));
    }
    Ok(certs)
}

fn build_tls(cert_path: &str, key_path: &str) -> Result<TlsAcceptor, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let certs = read_certs(cert_path).map_err(|e| format!("serve: PURSC_TLS_CERT: {e}"))?;
    let key_file = std::fs::File::open(key_path).map_err(|e| format!("serve: cannot read PURSC_TLS_KEY '{key_path}': {e}"))?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(key_file))
        .map_err(|e| format!("serve: invalid TLS private key '{key_path}': {e}"))?
        .ok_or_else(|| format!("serve: no private key found in '{key_path}'"))?;
    let cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("serve: TLS config error: {e}"))?;
    let mut cfg = cfg;
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

fn load_tls() -> Option<TlsAcceptor> {
    match (std::env::var("PURSC_TLS_CERT").ok(), std::env::var("PURSC_TLS_KEY").ok()) {
        (None, None) => None,
        (Some(_), None) | (None, Some(_)) => crate::throw("serve: set both PURSC_TLS_CERT and PURSC_TLS_KEY"),
        (Some(c), Some(k)) => match build_tls(&c, &k) {
            Ok(acc) => Some(acc),
            Err(e) => crate::throw(&e),
        },
    }
}

fn send_buffer() -> usize {
    static CAP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| env_u64("PURSC_SEND_BUFFER", 4 * 1024 * 1024) as usize)
}

impl<T> Outbox<T> {
    fn new(abort: Option<Rc<Notify>>) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Outbox { queue: VecDeque::new(), bytes: 0, ended: false, closed: false, overflow: false, waker: None, drained: vec![], abort }))
    }

    fn push(&mut self, item: T, len: usize) -> bool {
        if self.closed || self.ended { return false }
        if !self.queue.is_empty() && self.bytes + len > send_buffer() {
            self.overflow = true;
            self.close();
            if let Some(abort) = &self.abort { abort.notify_one() }
            return false;
        }
        self.bytes += len;
        self.queue.push_back((item, len));
        self.wake();
        true
    }

    fn end(&mut self) {
        self.ended = true;
        self.wake();
    }

    fn close(&mut self) {
        self.closed = true;
        self.queue.clear();
        self.bytes = 0;
        self.drained.clear();
        self.wake();
    }

    fn wake(&mut self) {
        if let Some(w) = self.waker.take() { w.wake() }
    }

    fn poll_pop(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<T>, Overflow>> {
        if self.overflow { return Poll::Ready(Err(Overflow)) }
        if let Some((item, len)) = self.queue.pop_front() {
            self.bytes -= len;
            if self.queue.is_empty() { run_later(std::mem::take(&mut self.drained)) }
            return Poll::Ready(Ok(Some(item)));
        }
        if self.ended || self.closed { return Poll::Ready(Ok(None)) }
        self.waker = Some(cx.waker().clone());
        Poll::Pending
    }

    fn on_drain(&mut self, k: Own) {
        if self.closed { return }
        if self.queue.is_empty() { run_later(vec![k]) } else { self.drained.push(k) }
    }
}

/// On a later loop turn, so a callback that writes again doesn't recurse.
fn run_later(ks: Vec<Own>) {
    if ks.is_empty() { return }
    spawn_local(async move {
        for k in ks { unsafe { run_callback(k.raw(), &[]) } }
    });
}

/// Labels of the request and response fields.
const LABELS: [u64; 8] = [label::METHOD, label::PATH, label::QUERY, label::BODY, label::STATUS, label::HEADERS, label::NAME, label::VALUE];
/// Respond callbacks by id: open until answered, then holding the response until its connection takes it, or
/// holding the connection's sender when it waits for the response.
enum Responder { Open, Done(Reply), Waiting(oneshot::Sender<Reply>) }
static mut RESPONDERS: BTreeMap<i64, Responder> = BTreeMap::new();
static mut WRITERS: BTreeMap<i64, Rc<RefCell<Outbox<Bytes>>>> = BTreeMap::new();
static mut SOCKETS: BTreeMap<i64, Rc<RefCell<Outbox<Message>>>> = BTreeMap::new();
/// The unread bodies of `serveBody` requests, until their request is answered.
static mut READERS: BTreeMap<i64, BodyIn> = BTreeMap::new();

enum BodyIn { Ready(Incoming), Reading, Ended }

/// How a server calls its handler: with the request and its whole body (`serve`), and also its `Reply`
/// (`serveReply`), or with the request, a `BodyReader` and its `Reply` before the body is read (`serveBody`).
#[derive(Clone, Copy, PartialEq)]
enum Mode { Whole, Reply, Body }
static mut NEXT_ID: i64 = 0;

unsafe fn next_id() -> i64 {
    NEXT_ID += 1;
    NEXT_ID
}

struct Server {
    handler: u64,
    served: Cell<u64>,
    open: Cell<usize>,
    max: u64,
    max_body: usize,
    header_timeout: Option<Duration>,
    request_timeout: Option<Duration>,
    shutdown_timeout: Duration,
    draining: Cell<bool>,
    drain: Notify,
    stop: Notify,
    mode: Mode,
    forward_kids: bool,
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve(port: u64, handler: u64) -> u64 {
    effect(serve_code, &[port, handler])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve_reply(port: u64, handler: u64) -> u64 {
    effect(serve_reply_code, &[port, handler])
}

extern "C-unwind" fn serve_code(f: u64, _: u64) -> u64 {
    unsafe { serve(f, Mode::Whole) }
    UNIT
}

extern "C-unwind" fn serve_reply_code(f: u64, _: u64) -> u64 {
    unsafe { serve(f, Mode::Reply) }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve_body(port: u64, handler: u64) -> u64 {
    effect(serve_body_code, &[port, handler])
}

extern "C-unwind" fn serve_body_code(f: u64, _: u64) -> u64 {
    unsafe { serve(f, Mode::Body) }
    UNIT
}

/// Serves on 127.0.0.1 until this worker has answered `PURSC_MAX_REQUESTS` requests (forever when unset), and no
/// connection of it is still open.
///
/// With N workers on Linux, all N listeners are bound with SO_REUSEPORT before the first fork, so the port never
/// closes and the kernel spreads new connections over the live listeners by hash. Elsewhere SO_REUSEPORT does not
/// balance, so one listener is bound and every worker accepts on its own copy of it. Forking is safe here because the
/// program thread is the only thread that allocates or prints, and the main thread only waits in join, so no
/// lock is held by a thread the child lacks. The event loop must not exist yet, since its epoll instance would be
/// shared with the children. Each child keeps its own listener, serves, reports its stats and exits, so it never
/// returns into the program. The parent is worker 0 and returns once every worker is reaped.
unsafe fn serve(f: u64, mode: Mode) {
    let port = (cap(f, 0) as i64 >> 1) as u16;
    let host: std::net::IpAddr = std::env::var("PURSC_HOST").ok().and_then(|s| s.parse().ok()).unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let tls = load_tls();
    let n = workers();
    if n > 1 && started() {
        eprintln!("[pursc] start async work after serve, not before: workers fork from the program's thread");
        std::process::exit(1)
    }
    let handoff = std::env::var("PURSC_HANDOFF_FD").ok().and_then(|f| f.parse::<i32>().ok());
    let reuseport = n > 1 && cfg!(target_os = "linux") && handoff.is_none();
    let bound = match handoff {
        Some(fd) => dev_listener(fd, host, port).map(|l| vec![l]),
        None => (0..if reuseport { n } else { 1 }).map(|_| listener(host, port, reuseport)).collect::<io::Result<Vec<_>>>(),
    };
    let mut listeners = match bound {
        Ok(l) => l,
        Err(e) => crate::throw(&format!("serve: cannot listen on {host}:{port}: {e}")),
    };
    let links = crate::workers::links(n);
    let parent = std::process::id() as i32;
    let mut me = 0;
    if n > 1 { rt_trace_before_fork(); }
    for i in 1..n {
        match libc::fork() {
            0 => { me = i; break }
            pid if pid < 0 => panic!("fork: {}", io::Error::last_os_error()),
            pid => KIDS[i - 1].store(pid, Ordering::SeqCst),
        }
    }
    let mine = listeners.swap_remove(if reuseport { me } else { 0 });
    listeners.clear();
    if me > 0 { become_worker(parent) }
    if n > 1 { rt_trace_after_fork(me as u64); }
    crate::workers::start(me, crate::workers::link(me, links));
    let watcher = (me == 0 && n > 1).then(|| thread::spawn(move || watch(n - 1)));
    let server = Rc::new(Server {
        handler: cap(f, 1),
        served: Cell::new(0),
        open: Cell::new(0),
        max: env_u64("PURSC_MAX_REQUESTS", u64::MAX),
        max_body: env_u64("PURSC_MAX_BODY", 10 * 1024 * 1024) as usize,
        header_timeout: env_timeout_ms("PURSC_HEADER_TIMEOUT_MS", 10_000),
        request_timeout: env_timeout_ms("PURSC_REQUEST_TIMEOUT_MS", 30_000),
        shutdown_timeout: Duration::from_millis(env_u64("PURSC_SHUTDOWN_TIMEOUT_MS", 10_000)),
        draining: Cell::new(false),
        drain: Notify::new(),
        stop: Notify::new(),
        mode,
        forward_kids: me == 0 && n > 1,
    });
    let signalled = run(server, mine, tls);
    if me > 0 { rt_report_stats(); std::process::exit(0) }
    crate::workers::stop();
    // On Node the signal ends the process. Here the program runs on after the server drains, so the timers still set,
    // such as a repeating one that `leader` started, are cleared rather than keeping it alive.
    if signalled { crate::timer::clear_all() }
    if let Some(w) = watcher { let _ = w.join(); }
}

/// Workers to run: `PURSC_WORKERS`, else one per core, within 1..=MAX_WORKERS.
fn workers() -> usize {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    std::env::var("PURSC_WORKERS").ok().and_then(|n| n.parse().ok()).unwrap_or(cores).clamp(1, MAX_WORKERS)
}

/// A listener on `host:port`. SO_REUSEPORT is set only for Linux workers, so a server still refuses to share its
/// port with another process.
fn listener(host: std::net::IpAddr, port: u16, reuseport: bool) -> io::Result<StdListener> {
    let domain = if host.is_ipv6() { Domain::IPV6 } else { Domain::IPV4 };
    let s = Socket::new(domain, Type::STREAM, None)?;
    s.set_reuse_address(true)?;
    if reuseport { s.set_reuse_port(true)? }
    s.bind(&SocketAddr::new(host, port).into())?;
    s.listen(1024)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

mod handoff {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../handoff.rs"));
}

/// Under `pursc watch` or `pursc serve` (`PURSC_HANDOFF_FD`), the listening socket the previous build of this program
/// bound for the same address, else a new one that is handed to the watcher for the next build (see handoff.rs).
/// Workers then share it as they do outside Linux.
fn dev_listener(fd: i32, host: std::net::IpAddr, port: u16) -> io::Result<StdListener> {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd};
    // The descriptor is inherited by whatever this program runs, with the variable. Only a Unix socket is ours.
    let unix = unsafe {
        let mut addr: libc::sockaddr_storage = std::mem::zeroed();
        let mut len = std::mem::size_of_val(&addr) as libc::socklen_t;
        libc::getsockname(fd, (&mut addr as *mut libc::sockaddr_storage).cast(), &mut len) == 0 && addr.ss_family as i32 == libc::AF_UNIX
    };
    if !unix { return listener(host, port, false) }
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    let mut sock = unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) };
    if writeln!(sock, "LISTEN {} {host} {port}", std::process::id()).is_err() { return listener(host, port, false) }
    let fd = sock.as_raw_fd();
    match unsafe { handoff::recv_fd(fd) } {
        Ok((b'Y', Some(inherited))) => {
            let l = unsafe { StdListener::from_raw_fd(inherited) };
            l.set_nonblocking(true)?;
            Ok(l)
        }
        _ => {
            let l = listener(host, port, false)?;
            let _ = unsafe { handoff::send_fd(fd, b'B', Some(l.as_raw_fd())) };
            Ok(l)
        }
    }
}

/// First step in a forked worker: it dies with the parent's thread, and it counts its own cells from here on.
/// Without PR_SET_PDEATHSIG, a thread checks every second that the parent is still there.
unsafe fn become_worker(parent: i32) {
    #[cfg(target_os = "linux")]
    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) != 0 { std::process::exit(1) }
    #[cfg(not(target_os = "linux"))]
    thread::spawn(move || {
        while libc::getppid() == parent { thread::sleep(Duration::from_secs(1)) }
        libc::kill(libc::getpid(), libc::SIGTERM);
    });
    if libc::getppid() != parent { std::process::exit(1) }
    rt_stats_from_here();
}

/// Reaps the workers as they exit. A worker that exits with status 0 has answered its requests. Any other exit
/// outside a shutdown is logged, and it stops the server with status 1, since the other workers die with it.
fn watch(workers: usize) {
    for _ in 0..workers {
        let mut st = 0;
        let pid = unsafe { libc::waitpid(-1, &mut st, 0) };
        if pid < 0 { return }
        for k in &KIDS { let _ = k.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst); }
        if (libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0) || STOPPING.load(Ordering::SeqCst) { continue }
        let how = if libc::WIFSIGNALED(st) { format!("was killed by signal {}", libc::WTERMSIG(st)) } else { format!("exited with status {}", libc::WEXITSTATUS(st)) };
        eprintln!("[pursc] worker {pid} {how}; stopping the server");
        std::process::exit(1)
    }
}

impl Server {
    fn close_one(&self) {
        self.open.set(self.open.get() - 1);
        if self.open.get() == 0 && (self.served.get() >= self.max || self.draining.get()) {
            self.stop.notify_one();
        }
    }
}

/// Serves until the server is stopped; true when a signal stopped it.
fn run(server: Rc<Server>, listener: StdListener, tls: Option<TlsAcceptor>) -> bool {
    let signalled = Rc::new(Cell::new(false));
    let s = signalled.clone();
    block_on(async move { s.set(accept(listener, server, tls).await) });
    signalled.get()
}

/// Runs hyper's HTTP/2 streams as tasks on the program's thread, where the handlers' values live.
#[derive(Clone, Copy)]
struct LocalExec;

impl<F: std::future::Future + 'static> hyper::rt::Executor<F> for LocalExec {
    fn execute(&self, fut: F) { spawn_local(fut); }
}

/// One connection, served as HTTP/2 when `h2` (ALPN `h2` under TLS, the prior-knowledge preface without), else HTTP/1.
/// `abort` drops it at once. HTTP/1 closes with `Connection: close`, which HTTP/2 has no use for: a request that ends
/// an HTTP/2 connection notifies `done`, which sends GOAWAY and lets the other streams finish. A stream that falls
/// `PURSC_SEND_BUFFER` behind is reset alone instead of aborting the connection. An HTTP/2 connection whose first
/// request has not begun within the header timeout is dropped, as hyper's HTTP/1 header timeout does for HTTP/1.
async fn serve_io<I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static>(io: I, h2: bool, server: Rc<Server>) {
    let (abort, done, started) = (Rc::new(Notify::new()), Rc::new(Notify::new()), Cell::new(false));
    let svc = service_fn(|req| {
        started.set(true);
        request(server.clone(), abort.clone(), done.clone(), req)
    });
    let io = TokioIo::new(io);
    if h2 {
        let first = async {
            if let Some(d) = server.header_timeout {
                tokio::time::sleep(d).await;
                if !started.get() { return }
            }
            std::future::pending().await
        };
        drive(http2::Builder::new(LocalExec).serve_connection(io, svc), |c| c.graceful_shutdown(), first, &server, &abort, &done).await;
    } else {
        let mut builder = http1::Builder::new();
        if let Some(d) = server.header_timeout {
            builder.timer(TokioTimer::new()).header_read_timeout(d);
        }
        drive(builder.serve_connection(io, svc).with_upgrades(), |c| c.graceful_shutdown(), std::future::pending::<()>(), &server, &abort, &done).await;
    }
    server.close_one();
}

/// Runs `conn` until it ends, `abort` or `stop` drops it, or a drain or `done` shuts it down gracefully.
async fn drive<C: std::future::Future>(conn: C, shutdown: impl FnOnce(Pin<&mut C>), stop: impl std::future::Future, server: &Server, abort: &Notify, done: &Notify) {
    tokio::pin!(conn);
    tokio::select! {
        _ = &mut conn => {}
        _ = abort.notified() => {}
        _ = stop => {}
        _ = async { tokio::select! { _ = server.drain.notified() => {}, _ = done.notified() => {} } } => {
            shutdown(conn.as_mut());
            tokio::select! {
                _ = &mut conn => {}
                _ = abort.notified() => {}
            }
        }
    }
}

/// The HTTP/2 connection preface that a prior-knowledge (h2c) client opens with.
const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Whether a plain-TCP client opens with the HTTP/2 preface, peeked so HTTP/1 reads the bytes as if untouched. A
/// preface that arrives in pieces is peeked again a millisecond later.
async fn h2c(s: &TcpStream) -> bool {
    let mut buf = [0u8; 24];
    loop {
        match s.peek(&mut buf).await {
            Ok(n) if n > 0 && buf[..n] == PREFACE[..n] => if n == PREFACE.len() { return true },
            _ => return false,
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// `f`, cut off after `d` when there is one.
async fn within<F: std::future::Future>(d: Option<Duration>, f: F) -> Option<F::Output> {
    match d {
        Some(d) => tokio::time::timeout(d, f).await.ok(),
        None => Some(f.await),
    }
}

async fn wait_sig(sig: &mut Option<tokio::signal::unix::Signal>) {
    match sig {
        Some(s) => { s.recv().await; }
        None => std::future::pending::<()>().await,
    }
}

async fn accept(listener: StdListener, server: Rc<Server>, tls: Option<TlsAcceptor>) -> bool {
    let listener = TcpListener::from_std(listener).expect("listening");
    let mut sigint = signal(SignalKind::interrupt()).ok();
    let mut sigterm = signal(SignalKind::terminate()).ok();
    loop {
        tokio::select! {
            conn = listener.accept() => {
                let Ok((stream, _)) = conn else { continue };
                if server.draining.get() { continue }
                let _ = stream.set_nodelay(true);
                let server = server.clone();
                let tls = tls.clone();
                server.open.set(server.open.get() + 1);
                spawn_local(async move {
                    let d = server.header_timeout;
                    match tls {
                        Some(acc) => match within(d, acc.accept(stream)).await {
                            Some(Ok(s)) => {
                                let h2 = s.get_ref().1.alpn_protocol() == Some(b"h2");
                                serve_io(s, h2, server).await
                            }
                            _ => server.close_one(),
                        },
                        None => match within(d, h2c(&stream)).await {
                            Some(h2) => serve_io(stream, h2, server).await,
                            None => server.close_one(),
                        },
                    }
                });
            }
            _ = server.stop.notified() => return false,
            _ = wait_sig(&mut sigint) => break,
            _ = wait_sig(&mut sigterm) => break,
        }
    }
    if server.forward_kids {
        STOPPING.store(true, Ordering::SeqCst);
        for k in &KIDS {
            let p = k.load(Ordering::SeqCst);
            if p > 0 { unsafe { libc::kill(p, libc::SIGTERM) }; }
        }
    }
    server.draining.set(true);
    server.drain.notify_waiters();
    drain_pool();
    if server.open.get() > 0 {
        let _ = tokio::time::timeout(server.shutdown_timeout, server.stop.notified()).await;
    }
    true
}

/// Reads the body (capped at `server.max_body`), or leaves it to the handler under `serveBody`, then answers. The request that reaches `max` or runs during
/// shutdown closes its connection.
async fn request(server: Rc<Server>, abort: Rc<Notify>, done: Rc<Notify>, mut req: Request<Incoming>) -> Result<Response<ResBody>, Infallible> {
    let trace_on = unsafe { rt_trace_enabled() != 0 };
    let t0 = trace_on.then(std::time::Instant::now);
    let upgrade = req.headers().get(hyper::header::UPGRADE).is_some_and(|u| u.as_bytes().eq_ignore_ascii_case(b"websocket")).then(|| hyper::upgrade::on(&mut req));
    let (parts, body) = req.into_parts();
    struct DropReader(i64);
    impl Drop for DropReader {
        fn drop(&mut self) { unsafe { READERS.remove(&self.0); } }
    }
    let (body, reader) = if server.mode == Mode::Body {
        let id = unsafe { next_id() };
        unsafe { READERS.insert(id, BodyIn::Ready(body)) };
        (Bytes::new(), Some(DropReader(id)))
    } else {
        match read_body(&server, body).await {
            Ok(b) => (b, None),
            Err(res) => return Ok(res),
        }
    };
    let served = server.served.get() + 1;
    server.served.set(served);
    let (method, path, query) = (parts.method.as_str(), parts.uri.path(), parts.uri.query().unwrap_or(""));
    if trace_on {
        unsafe { rt_trace_http_start(served, method.as_ptr(), method.len() as u64, path.as_ptr(), path.len() as u64, u64::from(server.mode != Mode::Whole)) };
    }
    let reply = if server.mode != Mode::Whole {
        match unsafe { call_async(&server, method, path, query, &parts.headers, &body, reader.as_ref().map(|r| r.0)) } {
            Ok(reply) => reply,
            Err((id, rx)) => {
                struct DropResponder(i64);
                impl Drop for DropResponder {
                    fn drop(&mut self) { unsafe { RESPONDERS.remove(&self.0); } }
                }
                let _guard = DropResponder(id);
                match server.request_timeout {
                    Some(d) => match tokio::time::timeout(d, rx).await {
                        Ok(r) => r.unwrap_or_else(|_| internal_error()),
                        Err(_) => Reply::Whole((504, vec![], b"Gateway Timeout".to_vec())),
                    },
                    None => rx.await.unwrap_or_else(|_| internal_error()),
                }
            }
        }
    } else {
        Reply::Whole(unsafe { call(&server, method, path, query, &parts.headers, &body) })
    };
    if served == server.max { drain_pool() }
    let close = served == server.max || server.draining.get() || matches!(&reply, Reply::Whole((408 | 504, _, _)));
    let h2 = parts.version == Version::HTTP_2;
    if close && h2 { done.notify_one() }
    let res = match reply {
        Reply::Whole((status, headers, out)) => respond(status, headers, out, close),
        Reply::Stream(status, headers, id, outbox) => {
            if !h2 {
                let mut b = outbox.borrow_mut();
                if b.overflow { abort.notify_one() } else { b.abort = Some(abort) }
            }
            head(status, headers, close).body(http_body_util::Either::Right(Chunks(id, outbox))).unwrap_or_else(|_| server_error())
        }
        Reply::WebSocket(callbacks) => match (upgrade, parts.headers.get(hyper::header::SEC_WEBSOCKET_KEY)) {
            (Some(on), Some(key)) => {
                let accept = derive_accept_key(key.as_bytes());
                server.open.set(server.open.get() + 1);
                let server = server.clone();
                spawn_local(async move {
                    websocket(on, callbacks, server.max_body).await;
                    server.close_one();
                });
                head(101, vec![(b"upgrade".to_vec(), b"websocket".to_vec()), (b"connection".to_vec(), b"Upgrade".to_vec()), (b"sec-websocket-accept".to_vec(), accept.into_bytes())], false)
                    .body(http_body_util::Either::Left(Full::default()))
                    .unwrap_or_else(|_| server_error())
            }
            _ => respond(400, vec![], b"Expected a WebSocket upgrade".to_vec(), close),
        },
    };
    if let Some(start) = t0 {
        unsafe { rt_trace_http_end(served, res.status().as_u16() as u64, start.elapsed().as_nanos() as u64) };
    }
    Ok(res)
}

/// The whole body, or the response that refuses it: 408 past `PURSC_REQUEST_TIMEOUT_MS`, 413 over `max_body`.
async fn read_body(server: &Server, body: Incoming) -> Result<Bytes, Response<ResBody>> {
    // A Content-Length over the limit is refused before the body is read, so a client that sent `Expect:
    // 100-continue` gets the 413 instead of a 100 and then a connection closed under its upload, which macOS reports
    // as a reset that loses the 413.
    if body.size_hint().lower() > server.max_body as u64 {
        return Err(respond(413, vec![], b"Payload Too Large".to_vec(), true));
    }
    let collect_body = http_body_util::Limited::new(body, server.max_body).collect();
    match match server.request_timeout {
        Some(d) => match tokio::time::timeout(d, collect_body).await {
            Ok(r) => r,
            Err(_) => return Err(respond(408, vec![], b"Request Timeout".to_vec(), true)),
        },
        None => collect_body.await,
    } {
        Ok(c) => Ok(c.to_bytes()),
        Err(e) if e.downcast_ref::<http_body_util::LengthLimitError>().is_some() => Err(respond(413, vec![], b"Payload Too Large".to_vec(), false)),
        Err(_) => Err(respond(400, vec![], vec![], false)),
    }
}

/// JavaScript's `decodeURIComponent`: `Nothing` for a bad `%` escape or escaped bytes that are not UTF-8.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_percent_decode(just: u64, nothing: u64, s: u64) -> u64 {
    maybe_str(just, nothing, percent_decode(&utf8(s)))
}

/// JavaScript's `encodeURIComponent`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_percent_encode(s: u64) -> u64 {
    let mut out = Vec::new();
    for &b in &*utf8(s) {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => out.push(b),
            _ => out.extend_from_slice(format!("%{b:02X}").as_bytes()),
        }
    }
    new_str(&[&out])
}

pub(crate) fn percent_decode(s: &[u8]) -> Option<String> {
    let nib = |b: u8| (b as char).to_digit(16);
    let (mut out, mut i) = (Vec::with_capacity(s.len()), 0);
    while i < s.len() {
        if s[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push((nib(hex[0])? * 16 + nib(hex[1])?) as u8);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn internal_error() -> Reply { Reply::Whole((500, vec![], b"Internal Server Error".to_vec())) }

unsafe fn request_record(method: &str, path: &str, query: &str, headers: &hyper::HeaderMap, body: &[u8]) -> u64 {
    let [m, p, q, b, _, hs, nm, vl] = LABELS;
    let harr = rt_alloc(ARR, 1 + headers.len() as u64);
    *harr.add(1) = headers.len() as u64;
    for (i, (k, v)) in headers.iter().enumerate() {
        let h = rt_alloc(REC, 4);
        *h.add(1) = nm;
        *h.add(2) = new_str(&[k.as_str().as_bytes()]);
        *h.add(3) = vl;
        *h.add(4) = new_str(&[v.as_bytes()]);
        *harr.add(2 + i) = h as u64;
    }
    let req = rt_alloc(REC, 10);
    *req.add(1) = m;
    *req.add(2) = new_str(&[method.as_bytes()]);
    *req.add(3) = p;
    *req.add(4) = new_str(&[path.as_bytes()]);
    *req.add(5) = q;
    *req.add(6) = new_str(&[query.as_bytes()]);
    *req.add(7) = hs;
    *req.add(8) = harr as u64;
    *req.add(9) = b;
    *req.add(10) = new_str(&[body]);
    req as u64
}

/// Builds the request record, runs the handler's effect, and copies the response fields out. Caught exceptions
/// become a 500 instead of killing the worker.
unsafe fn call(server: &Server, method: &str, path: &str, query: &str, headers: &hyper::HeaderMap, body: &[u8]) -> Out {
    let req = request_record(method, path, query, headers, body);
    inc(server.handler);
    let mut eff = 0u64;
    if rt_try_apply(server.handler, req, &mut eff) == 0 {
        return (500, vec![], b"Internal Server Error".to_vec());
    }
    let mut res = 0u64;
    if rt_try_apply(eff, UNIT, &mut res) == 0 {
        return (500, vec![], b"Internal Server Error".to_vec());
    }
    let out = response(res);
    dec(res);
    out
}

/// Calls `handler req reply`, or `handler req reader reply` with a `serveBody` request's reader.
unsafe fn call_async(server: &Server, method: &str, path: &str, query: &str, headers: &hyper::HeaderMap, body: &[u8], reader: Option<i64>) -> Result<Reply, (i64, oneshot::Receiver<Reply>)> {
    let req = request_record(method, path, query, headers, body);
    let id = next_id();
    RESPONDERS.insert(id, Responder::Open);
    inc(server.handler);
    let (mut f, mut eff, mut res) = (0u64, 0u64, 0u64);
    let ok = rt_try_apply(server.handler, req, &mut f) == 1
        && reader.is_none_or(|r| { let g = f; rt_try_apply(g, imm(r), &mut f) == 1 })
        && rt_try_apply(f, imm(id), &mut eff) == 1
        && rt_try_apply(eff, UNIT, &mut res) == 1;
    if !ok {
        RESPONDERS.remove(&id);
        return Ok(internal_error());
    }
    dec(res);
    match RESPONDERS.remove(&id) {
        Some(Responder::Done(reply)) => Ok(reply),
        _ => {
            let (tx, rx) = oneshot::channel();
            RESPONDERS.insert(id, Responder::Waiting(tx));
            Err((id, rx))
        }
    }
}

unsafe fn settle(id: i64, reply: Reply) {
    match RESPONDERS.remove(&id) {
        Some(Responder::Open) => { RESPONDERS.insert(id, Responder::Done(reply)); }
        Some(Responder::Waiting(tx)) => { let _ = tx.send(reply); }
        Some(done) => { RESPONDERS.insert(id, done); close_unsent(reply) }
        None => close_unsent(reply),
    }
}

unsafe fn close_unsent(reply: Reply) {
    if let Reply::Stream(_, _, w, outbox) = reply {
        outbox.borrow_mut().close();
        WRITERS.remove(&w);
    }
}

fn id_of(v: u64) -> i64 { v as i64 >> 1 }

/// Answers the borrowed `Reply` value `r` with a whole response.
pub(crate) unsafe fn reply_whole(r: u64, out: Out) { settle(id_of(r), Reply::Whole(out)) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_reply(r: u64, res: u64) -> u64 { effect(reply_code, &[r, res]) }

extern "C-unwind" fn reply_code(f: u64, _: u64) -> u64 {
    unsafe { reply_whole(cap(f, 0), response(cap(f, 1))) }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_stream(r: u64, status: u64, headers: u64) -> u64 { effect(stream_code, &[r, status, headers]) }

extern "C-unwind" fn stream_code(f: u64, _: u64) -> u64 {
    unsafe {
        let outbox = Outbox::new(None);
        let w = next_id();
        WRITERS.insert(w, outbox.clone());
        settle(id_of(cap(f, 0)), Reply::Stream(id_of(cap(f, 1)) as u16, header_list(cap(f, 2)), w, outbox));
        imm(w)
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_write(w: u64, chunk: u64) -> u64 { effect(write_code, &[w, chunk]) }

extern "C-unwind" fn write_code(f: u64, _: u64) -> u64 {
    unsafe {
        let w = id_of(cap(f, 0));
        let chunk = utf8(cap(f, 1));
        let sent = WRITERS.get(&w).is_some_and(|b| b.borrow_mut().push(Bytes::from(chunk.to_vec()), chunk.len()));
        if !sent { WRITERS.remove(&w); }
        if sent { TRUE } else { FALSE }
    }
}

/// `readChunkFx reader err ok`: `ok` gets the body's next chunk as a buffer, or null once it has ended, and `err`
/// the message when the client fails mid-body, a read is already pending, or the request has been answered.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_read_chunk(r: u64, err: u64, ok: u64) -> u64 { effect(read_chunk_code, &[r, err, ok]) }

extern "C-unwind" fn read_chunk_code(f: u64, _: u64) -> u64 {
    unsafe {
        let id = id_of(cap(f, 0));
        let (err, ok) = (Own::share(cap(f, 1)), Own::share(cap(f, 2)));
        let state = READERS.get_mut(&id).map(|s| std::mem::replace(s, BodyIn::Reading));
        spawn(async move {
            let (after, next) = match state {
                Some(BodyIn::Ready(mut body)) => loop {
                    match body.frame().await {
                        Some(Ok(frame)) => match frame.into_data() {
                            Ok(d) if !d.is_empty() => break (Some(BodyIn::Ready(body)), Ok(Some(d))),
                            _ => continue,
                        },
                        Some(Err(e)) => break (Some(BodyIn::Ended), Err(format!("reading the request body: {e}"))),
                        None => break (Some(BodyIn::Ended), Ok(None)),
                    }
                },
                Some(BodyIn::Ended) => (Some(BodyIn::Ended), Ok(None)),
                Some(BodyIn::Reading) => (None, Err("readChunk: a read of this body is already pending".to_string())),
                None => (None, Err("readChunk: the request has been answered, and its body is gone".to_string())),
            };
            if let (Some(after), Some(s)) = (after, READERS.get_mut(&id)) { *s = after }
            let (k, v) = match next {
                Ok(chunk) => (ok, chunk.map_or(NULLISH, |d| crate::buffer::new_buf(&[&d]))),
                Err(msg) => (err, new_str(&[msg.as_bytes()])),
            };
            dec(rt_apply(rt_apply(k.into_raw(), v), UNIT));
        });
        UNIT
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_end(w: u64) -> u64 { effect(end_code, &[w]) }

extern "C-unwind" fn end_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Some(b) = WRITERS.remove(&id_of(cap(f, 0))) { b.borrow_mut().end() }
    }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_on_drain(w: u64, k: u64) -> u64 { effect(on_drain_code, &[w, k]) }

extern "C-unwind" fn on_drain_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Some(b) = WRITERS.get(&id_of(cap(f, 0))) { b.borrow_mut().on_drain(Own::share(cap(f, 1))) }
    }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_accept_websocket(r: u64, open: u64, message: u64, close: u64) -> u64 {
    effect(accept_websocket_code, &[r, open, message, close])
}

extern "C-unwind" fn accept_websocket_code(f: u64, _: u64) -> u64 {
    unsafe { settle(id_of(cap(f, 0)), Reply::WebSocket([Own::share(cap(f, 1)), Own::share(cap(f, 2)), Own::share(cap(f, 3))])) }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ws_send(ws: u64, text: u64) -> u64 { effect(ws_send_code, &[ws, text]) }

extern "C-unwind" fn ws_send_code(f: u64, _: u64) -> u64 {
    unsafe {
        let message = Message::text(String::from_utf8_lossy(&utf8(cap(f, 1))).into_owned());
        let len = message.len();
        if SOCKETS.get(&id_of(cap(f, 0))).is_some_and(|b| b.borrow_mut().push(message, len)) { TRUE } else { FALSE }
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ws_on_drain(ws: u64, k: u64) -> u64 { effect(ws_on_drain_code, &[ws, k]) }

extern "C-unwind" fn ws_on_drain_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Some(b) = SOCKETS.get(&id_of(cap(f, 0))) { b.borrow_mut().on_drain(Own::share(cap(f, 1))) }
    }
    UNIT
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_ws_close(ws: u64) -> u64 { effect(ws_close_code, &[ws]) }

extern "C-unwind" fn ws_close_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Some(b) = SOCKETS.get(&id_of(cap(f, 0))) { b.borrow_mut().push(Message::Close(None), 0); }
    }
    UNIT
}

/// An overflowed outbox drops the socket without a closing handshake, since the client isn't reading.
async fn websocket(on: OnUpgrade, [open, message, close]: [Own; 3], max_message: usize) {
    let Ok(io) = on.await else { return };
    let config = WebSocketConfig::default().max_message_size(Some(max_message)).max_frame_size(Some(max_message));
    let (mut sink, mut incoming) = WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Server, Some(config)).await.split();
    let abort = Rc::new(Notify::new());
    let outbox = Outbox::new(Some(abort.clone()));
    let id = unsafe { next_id() };
    unsafe {
        SOCKETS.insert(id, outbox.clone());
        run_callback(open.raw(), &[imm(id)]);
    }
    let run = async {
        loop {
            tokio::select! {
                m = incoming.next() => match m {
                    Some(Ok(Message::Text(t))) => unsafe { run_callback(message.raw(), &[imm(id), new_str(&[t.as_bytes()])]) },
                    Some(Ok(Message::Binary(b))) => unsafe { run_callback(message.raw(), &[imm(id), new_str(&[&b])]) },
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                },
                m = std::future::poll_fn(|cx| outbox.borrow_mut().poll_pop(cx)) => {
                    let Ok(Some(m)) = m else { break };
                    let closing = matches!(m, Message::Close(_));
                    if sink.send(m).await.is_err() || closing { break }
                }
            }
        }
    };
    tokio::select! {
        _ = run => {}
        _ = abort.notified() => {}
    }
    let dropped = outbox.borrow().overflow;
    outbox.borrow_mut().close();
    if !dropped { let _ = sink.close().await; }
    unsafe {
        SOCKETS.remove(&id);
        run_callback(close.raw(), &[]);
    }
}

/// A throw is dropped, so a failing callback doesn't end the worker.
pub(crate) unsafe fn run_callback(f: u64, args: &[u64]) {
    inc(f);
    let mut v = f;
    for (i, &a) in args.iter().enumerate() {
        let mut out = 0;
        if rt_try_apply(v, a, &mut out) == 0 {
            for &rest in &args[i + 1..] { dec(rest) }
            return;
        }
        v = out;
    }
    let mut res = 0;
    if rt_try_apply(v, UNIT, &mut res) == 1 { dec(res) }
}

/// Reads status, headers and body of a response record, which is borrowed.
unsafe fn response(res: u64) -> Out {
    let [_, _, _, b, st, hs, _, _] = LABELS;
    (id_of(field(res, st)) as u16, header_list(field(res, hs)), utf8(field(res, b)).to_vec())
}

unsafe fn header_list(hs: u64) -> Headers {
    let [.., nm, vl] = LABELS;
    elems(hs).iter().map(|&h| (utf8(field(h, nm)).to_vec(), utf8(field(h, vl)).to_vec())).collect()
}

fn head(status: u16, headers: Headers, close: bool) -> hyper::http::response::Builder {
    let mut b = Response::builder().status(status);
    for (k, v) in headers { b = b.header(k, v) }
    if close { b = b.header(CONNECTION, "close") }
    b
}

fn respond(status: u16, headers: Headers, body: Vec<u8>, close: bool) -> Response<ResBody> {
    head(status, headers, close).body(http_body_util::Either::Left(Full::new(Bytes::from(body)))).unwrap_or_else(|_| server_error())
}

fn server_error() -> Response<ResBody> {
    let mut r = Response::new(http_body_util::Either::Left(Full::default()));
    *r.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    r
}

/// `fetchText url`, with `ok` and `err` taking the body or the failure message as strings.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_fetch_text(url: u64, ok: u64, err: u64) -> u64 { effect(fetch_code, &[url, ok, err]) }

extern "C-unwind" fn fetch_code(f: u64, _: u64) -> u64 {
    unsafe {
        let url = text(cap(f, 0));
        let (ok, err) = (Own::share(cap(f, 1)), Own::share(cap(f, 2)));
        let timeout_ms = env_u64("PURSC_FETCH_TIMEOUT_MS", 30_000);
        spawn(async move {
            let res = match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), do_fetch("GET".into(), url, vec![], vec![], timeout_ms)).await {
                Ok(r) => r,
                Err(_) => Err("request timed out".to_string()),
            };
            let (k, text) = match res {
                Ok((_, _, body)) => (ok, body),
                Err(msg) => (err, msg.into_bytes()),
            };
            let s = Own(new_str(&[&text]));
            dec(rt_apply(rt_apply(k.into_raw(), s.into_raw()), UNIT));
        });
        UNIT
    }
}

/// Canceler map for in-flight `fetch` calls.
static mut FETCH_CANCELERS: BTreeMap<i64, oneshot::Sender<()>> = BTreeMap::new();
static mut FETCH_NEXT_ID: i64 = 0;

/// Full HTTP/HTTPS client: `fetch method url headers body ok err` with `Response = { status, headers, body }`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_fetch(
    method: u64,
    url: u64,
    headers: u64,
    body: u64,
    ok: u64,
    err: u64,
) -> u64 {
    effect(fetch_req_code, &[method, url, headers, body, ok, err, FALSE])
}

/// `fetchBytes`: `rt_fetch` with the response body as an `ArrayBuffer`, the bytes as they arrived.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_fetch_bytes(method: u64, url: u64, headers: u64, body: u64, ok: u64, err: u64) -> u64 {
    effect(fetch_req_code, &[method, url, headers, body, ok, err, TRUE])
}

extern "C-unwind" fn cancel_fetch_code(f: u64, _: u64) -> u64 {
    unsafe {
        let cid = cap(f, 0) as i64 >> 1;
        if let Some(tx) = FETCH_CANCELERS.remove(&cid) { let _ = tx.send(()); }
        UNIT
    }
}

extern "C-unwind" fn fetch_req_code(f: u64, _: u64) -> u64 {
    unsafe {
        let method = text(cap(f, 0));
        let url = text(cap(f, 1));
        let (l_name, l_value) = (label::NAME, label::VALUE);
        let req_headers: Vec<(String, String)> = elems(cap(f, 2))
            .iter()
            .map(|&h| (text(field(h, l_name)), text(field(h, l_value))))
            .collect();
        let req_body = utf8(cap(f, 3)).to_vec();
        let (ok, err) = (Own::share(cap(f, 4)), Own::share(cap(f, 5)));
        let bytes = cap(f, 6) == TRUE;
        let timeout_ms = env_u64("PURSC_FETCH_TIMEOUT_MS", 30_000);
        FETCH_NEXT_ID += 1;
        let cid = FETCH_NEXT_ID;
        let (tx, rx) = oneshot::channel::<()>();
        FETCH_CANCELERS.insert(cid, tx);
        spawn(async move {
            tokio::select! {
                _ = rx => { FETCH_CANCELERS.remove(&cid); }
                timed = tokio::time::timeout(
                    std::time::Duration::from_millis(timeout_ms),
                    do_fetch(method, url, req_headers, req_body, timeout_ms),
                ) => {
                    FETCH_CANCELERS.remove(&cid);
                    let res = match timed {
                        Ok(r) => r,
                        Err(_) => Err("request timed out".to_string()),
                    };
                    match res {
                        Ok((status, out_headers, out_body)) => {
                            let resp = build_response(status, &out_headers, &out_body, bytes);
                            dec(rt_apply(rt_apply(ok.into_raw(), resp), UNIT));
                        }
                        Err(msg) => {
                            let s = Own(new_str(&[msg.as_bytes()]));
                            dec(rt_apply(rt_apply(err.into_raw(), s.into_raw()), UNIT));
                        }
                    }
                }
            }
        });
        effect(cancel_fetch_code, &[imm(cid)])
    }
}

/// Status, headers and body of a fetched response.
type Fetched = (u16, Vec<(String, String)>, Vec<u8>);

/// Bodies past this are cut off, over either transport.
const FETCH_MAX: usize = 64 * 1024 * 1024;

/// One request of `fetch`, `fetchBytes` or `fetchText`: `http://` over the pooled keep-alive connections, on the
/// loop; `https://` through ureq on a blocking thread.
async fn do_fetch(method: String, url: String, headers: Vec<(String, String)>, body: Vec<u8>, timeout_ms: u64) -> Result<Fetched, String> {
    if url.starts_with("https://") { return fetch_tls(method, url, headers, body, timeout_ms).await }
    let (host, addr, path) = parse_http_url(&url)?;
    let mut req = Request::builder().method(method.as_str()).uri(path);
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) { req = req.header(HOST, host) }
    for (k, v) in headers { req = req.header(k, v) }
    let mut req = req.body(Full::new(Bytes::from(body))).map_err(|e| e.to_string())?;
    if let Some(mut sender) = idle(&addr) {
        match sender.try_send_request(req).await {
            Ok(res) => return read(&addr, sender, res).await,
            Err(mut e) => match e.take_message() {
                Some(unsent) => req = unsent,
                None => return Err(e.into_error().to_string()),
            },
        }
    }
    let mut sender = connect(&addr).await?;
    sender.ready().await.map_err(|e| e.to_string())?;
    let res = sender.send_request(req).await.map_err(|e| e.to_string())?;
    read(&addr, sender, res).await
}

/// The `https://` client: one agent, so its TLS setup and keep-alive connections are shared by every request.
static TLS_AGENT: std::sync::LazyLock<ureq::Agent> = std::sync::LazyLock::new(|| ureq::Agent::config_builder().http_status_as_error(false).build().into());

fn send_tls(req: ureq::http::Request<impl ureq::AsSendBody>, timeout: Duration) -> Result<ureq::http::Response<ureq::Body>, String> {
    TLS_AGENT.run(TLS_AGENT.configure_request(req).timeout_global(Some(timeout)).build()).map_err(|e| e.to_string())
}

async fn fetch_tls(method: String, url: String, headers: Vec<(String, String)>, body: Vec<u8>, timeout_ms: u64) -> Result<Fetched, String> {
    let timeout = Duration::from_millis(timeout_ms);
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut builder = ureq::http::Request::builder().method(method.as_str()).uri(&url);
        for (k, v) in headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let mut resp = if body.is_empty() && matches!(method.as_str(), "GET" | "HEAD" | "DELETE" | "OPTIONS") {
            send_tls(builder.body(()).map_err(|e| e.to_string())?, timeout)?
        } else {
            send_tls(builder.body(body).map_err(|e| e.to_string())?, timeout)?
        };
        let status = resp.status().as_u16();
        let out_headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|vs| (k.as_str().to_string(), vs.to_string())))
            .collect();
        let mut out_body = Vec::new();
        resp.body_mut().as_reader().take(FETCH_MAX as u64 + 1).read_to_end(&mut out_body).map_err(|e| e.to_string())?;
        if out_body.len() > FETCH_MAX { return Err("length limit exceeded".to_string()) }
        Ok((status, out_headers, out_body))
    })
    .await
    .map_err(|e| e.to_string())?
}

unsafe fn build_response(status: u16, headers: &[(String, String)], body: &[u8], bytes: bool) -> u64 {
    let [l_body, l_status, l_headers, l_name, l_value] = [label::BODY, label::STATUS, label::HEADERS, label::NAME, label::VALUE];
    let arr = rt_alloc(ARR, 1 + headers.len() as u64);
    *arr.add(1) = headers.len() as u64;
    for (i, (k, v)) in headers.iter().enumerate() {
        let h = rt_alloc(REC, 4);
        *h.add(1) = l_name;
        *h.add(2) = new_str(&[k.as_bytes()]);
        *h.add(3) = l_value;
        *h.add(4) = new_str(&[v.as_bytes()]);
        *arr.add(2 + i) = h as u64;
    }
    let res = rt_alloc(REC, 6);
    *res.add(1) = l_status;
    *res.add(2) = imm(status as i64);
    *res.add(3) = l_headers;
    *res.add(4) = arr as u64;
    *res.add(5) = l_body;
    *res.add(6) = if bytes { crate::buffer::new_buf(&[body]) } else { new_str(&[body]) };
    res as u64
}

type Sender = client::SendRequest<Full<Bytes>>;

/// Keep-alive `http://` connections of this process's client, by address. Idle ones only: a connection in use is taken out.
static mut POOL: BTreeMap<String, Vec<Sender>> = BTreeMap::new();
/// Set once this worker has answered its last request: its pool is closed, so its connections to peers can close.
static mut DRAINING: bool = false;
const MAX_IDLE: usize = 8;

fn idle(addr: &str) -> Option<Sender> {
    let idle = unsafe { POOL.get_mut(addr)? };
    while let Some(sender) = idle.pop() {
        if !sender.is_closed() { return Some(sender) }
    }
    None
}

fn release(addr: &str, sender: Sender) {
    if unsafe { DRAINING } || sender.is_closed() { return }
    let idle = unsafe { POOL.entry(addr.to_string()).or_default() };
    if idle.len() < MAX_IDLE { idle.push(sender) }
}

fn drain_pool() {
    unsafe {
        DRAINING = true;
        POOL.clear();
    }
}

fn parse_http_url(url: &str) -> Result<(String, String, String), String> {
    let rest = url.strip_prefix("http://").ok_or("only http:// and https:// URLs are supported")?;
    let (host, path) = match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'?' => (&rest[..i], format!("/{}", &rest[i..])),
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let has_port = if let Some(after) = host.strip_prefix('[') { after.contains("]:") } else { host.contains(':') };
    let addr = if has_port { host.to_string() } else { format!("{host}:80") };
    Ok((host.to_string(), addr, path))
}

/// GET of an `http://` or `https://` URL. `http://` connections are pooled and reused; `https://` uses rustls via ureq.
async fn connect(addr: &str) -> Result<Sender, String> {
    let stream = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let (sender, conn) = client::handshake(TokioIo::new(stream)).await.map_err(|e| e.to_string())?;
    spawn_local(async move { let _ = conn.await; });
    Ok(sender)
}

async fn read(addr: &str, sender: Sender, res: Response<Incoming>) -> Result<Fetched, String> {
    let status = res.status().as_u16();
    let headers = res.headers().iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string()))).collect();
    let body = http_body_util::Limited::new(res.into_body(), FETCH_MAX).collect().await.map_err(|e| e.to_string())?.to_bytes();
    release(addr, sender);
    Ok((status, headers, body.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::{build_tls, env_u64, parse_http_url, percent_decode};

    #[test]
    fn percent_decodes_like_decode_uri_component() {
        assert_eq!(percent_decode(b"a%20b%2Fc+d").as_deref(), Some("a b/c+d"));
        assert_eq!(percent_decode("%C3%A9t%C3%A9 ✓".as_bytes()).as_deref(), Some("été ✓"));
        assert_eq!(percent_decode(b"%"), None);
        assert_eq!(percent_decode(b"%2"), None);
        assert_eq!(percent_decode(b"%+1"), None);
        assert_eq!(percent_decode(b"%C3"), None);
    }

    #[test]
    fn parse_http_urls() {
        assert_eq!(parse_http_url("http://example.com").unwrap(), ("example.com".into(), "example.com:80".into(), "/".into()));
        assert_eq!(parse_http_url("http://host?q=1").unwrap(), ("host".into(), "host:80".into(), "/?q=1".into()));
        assert_eq!(parse_http_url("http://[::1]:8080/p").unwrap(), ("[::1]:8080".into(), "[::1]:8080".into(), "/p".into()));
        assert_eq!(env_u64("PURSC_UNSET_TEST_VAR_XYZ", 42), 42);
        assert!(build_tls("/nonexistent/cert.pem", "/nonexistent/key.pem").is_err());
    }
}
