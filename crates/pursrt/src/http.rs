//! `Pursc.HTTP.serve`: an HTTP/1 server on hyper, driven by tokio's current-thread runtime on the program's
//! thread. Only that thread touches PureScript values: a request is read off the socket, turned into a
//! record and handled synchronously, and its response is copied out before the connection task awaits again.
//! With `PURSC_WORKERS` > 1 the program runs as that many such servers, one per process, each with its own heap.
use crate::{bytes, cap, dec, effect, elems, fields, inc, new_str, report_stats, rt_alloc, rt_apply, stats_from_here, UNIT};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::CONNECTION;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use socket2::{Domain, Socket, Type};
use std::cell::Cell;
use std::convert::Infallible;
use std::io;
use std::net::{SocketAddr, TcpListener as StdListener};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::{spawn_local, LocalSet};

const REC: u64 = 0xFFFE;
const MAX_WORKERS: usize = 64;
/// Pids of the forked workers, zeroed once reaped, so the signal handler only signals live workers.
static KIDS: [AtomicI32; MAX_WORKERS] = [const { AtomicI32::new(0) }; MAX_WORKERS];
static STOPPING: AtomicBool = AtomicBool::new(false);

/// Labels of the request fields and response fields, in the order the compiler passes them.
struct Server {
    handler: u64,
    labels: [u64; 7],
    served: Cell<u64>,
    max: u64,
    stop: Notify,
}

#[no_mangle]
pub unsafe extern "C" fn rt_serve(port: u64, handler: u64, method: u64, path: u64, body: u64, status: u64, headers: u64, name: u64, value: u64) -> u64 {
    effect(serve_code, &[port, handler, method, path, body, status, headers, name, value])
}

/// Serves on 127.0.0.1 until this worker has answered `PURSC_MAX_REQUESTS` requests (forever when unset).
///
/// With N workers, all N listeners are bound with SO_REUSEPORT before the first fork, so the port never closes
/// and the kernel spreads new connections over the live listeners by hash. Forking is safe here because the
/// program thread is the only thread that allocates or prints, and the main thread only waits in join, so no
/// lock is held by a thread the child lacks. Each child keeps its own listener, serves, reports its stats and
/// exits, so it never returns into the program. The parent is worker 0 and returns once every worker is reaped.
extern "C" fn serve_code(f: u64, _: u64) -> u64 {
    unsafe {
        let port = (cap(f, 0) as i64 >> 1) as u16;
        let max = std::env::var("PURSC_MAX_REQUESTS").ok().and_then(|n| n.parse().ok()).unwrap_or(u64::MAX);
        let server = Rc::new(Server { handler: cap(f, 1), labels: std::array::from_fn(|i| cap(f, 2 + i)), served: Cell::new(0), max, stop: Notify::new() });
        let n = workers();
        let mut listeners = (0..n).map(|_| listener(port, n > 1)).collect::<io::Result<Vec<_>>>().expect("binding the port");
        let parent = std::process::id() as i32;
        let mut me = 0;
        for i in 1..n {
            match libc::fork() {
                0 => { me = i; break }
                pid if pid < 0 => panic!("fork: {}", io::Error::last_os_error()),
                pid => KIDS[i - 1].store(pid, Ordering::SeqCst),
            }
        }
        let mine = listeners.swap_remove(me);
        listeners.clear();
        if me > 0 { become_worker(parent) }
        let watcher = (me == 0 && n > 1).then(|| { stop_on_signal(); thread::spawn(move || watch(n - 1)) });
        run(server, mine);
        if me > 0 { report_stats(); std::process::exit(0) }
        if let Some(w) = watcher { let _ = w.join(); }
    }
    UNIT
}

/// Workers to run: `PURSC_WORKERS`, else one per core, within 1..=MAX_WORKERS. Only Linux forks: elsewhere the
/// server stays a single process.
fn workers() -> usize {
    if !cfg!(target_os = "linux") { return 1 }
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    std::env::var("PURSC_WORKERS").ok().and_then(|n| n.parse().ok()).unwrap_or(cores).clamp(1, MAX_WORKERS)
}

/// A listener on 127.0.0.1. SO_REUSEPORT is set only with several workers, so a single server still refuses
/// to share its port with another process.
fn listener(port: u16, reuseport: bool) -> io::Result<StdListener> {
    let s = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    s.set_reuse_address(true)?;
    if reuseport { s.set_reuse_port(true)? }
    s.bind(&SocketAddr::from(([127, 0, 0, 1], port)).into())?;
    s.listen(1024)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

/// First step in a forked worker: it dies with the parent's thread, and it counts its own cells from here on.
unsafe fn become_worker(parent: i32) {
    #[cfg(target_os = "linux")]
    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) != 0 || libc::getppid() != parent { std::process::exit(1) }
    stats_from_here();
}

fn stop_on_signal() {
    for sig in [libc::SIGINT, libc::SIGTERM] { unsafe { libc::signal(sig, on_signal as *const () as libc::sighandler_t) }; }
}

/// Forwards the signal to the workers, waits for them, and exits. Only async-signal-safe calls are made.
extern "C" fn on_signal(sig: libc::c_int) {
    STOPPING.store(true, Ordering::SeqCst);
    for k in &KIDS { let p = k.load(Ordering::SeqCst); if p > 0 { unsafe { libc::kill(p, sig) }; } }
    for k in &KIDS { let p = k.load(Ordering::SeqCst); if p > 0 { unsafe { libc::waitpid(p, std::ptr::null_mut(), 0) }; } }
    unsafe { libc::_exit(128 + sig) }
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

fn run(server: Rc<Server>, listener: StdListener) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().expect("tokio runtime");
    rt.block_on(LocalSet::new().run_until(accept(listener, server)));
}

async fn accept(listener: StdListener, server: Rc<Server>) {
    let listener = TcpListener::from_std(listener).expect("listening");
    loop {
        tokio::select! {
            conn = listener.accept() => {
                let Ok((stream, _)) = conn else { continue };
                let _ = stream.set_nodelay(true);
                let server = server.clone();
                spawn_local(async move {
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service_fn(|req| request(server.clone(), req))).await;
                    if server.served.get() >= server.max { server.stop.notify_one() }
                });
            }
            _ = server.stop.notified() => return,
        }
    }
}

/// Reads the body, then answers synchronously. The request that reaches `max` closes its connection, so the
/// accept loop can stop once that connection has been written.
async fn request(server: Rc<Server>, req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = req.into_parts();
    let Ok(body) = body.collect().await else { return Ok(respond(400, vec![], vec![], false)) };
    let served = server.served.get() + 1;
    server.served.set(served);
    let (status, headers, out) = unsafe { call(&server, parts.method.as_str(), parts.uri.path(), &body.to_bytes()) };
    Ok(respond(status, headers, out, served == server.max))
}

/// Builds the request record, runs the handler's effect, and copies the response fields out.
unsafe fn call(server: &Server, method: &str, path: &str, body: &[u8]) -> (u16, Vec<(Vec<u8>, Vec<u8>)>, Vec<u8>) {
    let [m, p, b, st, hs, nm, vl] = server.labels;
    let req = rt_alloc(REC, 6);
    *req.add(1) = m;
    *req.add(2) = new_str(&[method.as_bytes()]);
    *req.add(3) = p;
    *req.add(4) = new_str(&[path.as_bytes()]);
    *req.add(5) = b;
    *req.add(6) = new_str(&[body]);
    inc(server.handler);
    let res = rt_apply(rt_apply(server.handler, req as u64), UNIT);
    let status = (field(res, st) as i64 >> 1) as u16;
    let headers = elems(field(res, hs)).iter().map(|&h| (bytes(field(h, nm)).to_vec(), bytes(field(h, vl)).to_vec())).collect();
    let out = bytes(field(res, b)).to_vec();
    dec(res);
    (status, headers, out)
}

/// The value of `label` in record `r`, which is borrowed.
unsafe fn field(r: u64, label: u64) -> u64 {
    let p = r as *mut u64;
    let pairs = std::slice::from_raw_parts(p.add(1), fields(p));
    pairs.chunks_exact(2).find(|c| c[0] == label).map(|c| c[1]).expect("record field")
}

fn respond(status: u16, headers: Vec<(Vec<u8>, Vec<u8>)>, body: Vec<u8>, close: bool) -> Response<Full<Bytes>> {
    let mut b = Response::builder().status(status);
    for (k, v) in headers { b = b.header(k, v) }
    if close { b = b.header(CONNECTION, "close") }
    b.body(Full::new(Bytes::from(body))).unwrap_or_else(|_| {
        let mut r = Response::new(Full::default());
        *r.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        r
    })
}
