//! `Pursc.HTTP`: an HTTP/1 server on hyper, on the program's event loop (the core runtime's aff.rs). `serve` answers synchronously
//! from its handler's effect. `serveAsync` hands the handler a respond callback, and the connection waits on a
//! oneshot until the callback runs, which can be after the handler awaits. Only the program's thread touches
//! PureScript values: a request is read off the socket, turned into a record and handled there, and its response is
//! copied out before the connection task awaits again. With `PURSC_WORKERS` > 1 the program runs as that many such
//! servers, one per process, each with its own heap.
use super::*;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1 as client;
use hyper::header::{CONNECTION, HOST};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use socket2::{Domain, Socket, Type};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io;
use std::net::{SocketAddr, TcpListener as StdListener};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Notify};
use tokio::task::spawn_local;

const MAX_WORKERS: usize = 64;
/// Pids of the forked workers, zeroed once reaped, so the signal handler only signals live workers.
static KIDS: [AtomicI32; MAX_WORKERS] = [const { AtomicI32::new(0) }; MAX_WORKERS];
static STOPPING: AtomicBool = AtomicBool::new(false);

/// Status, headers and body of a response.
type Out = (u16, Vec<(Vec<u8>, Vec<u8>)>, Vec<u8>);

/// Labels of the request and response fields.
const LABELS: [u64; 8] = [label::METHOD, label::PATH, label::QUERY, label::BODY, label::STATUS, label::HEADERS, label::NAME, label::VALUE];
/// Respond callbacks by id: open until answered, then holding the response until its connection takes it, or
/// holding the connection's sender when it waits for the response.
enum Responder { Open, Done(Out), Waiting(oneshot::Sender<Out>) }
static mut RESPONDERS: BTreeMap<i64, Responder> = BTreeMap::new();
static mut NEXT_ID: i64 = 0;

struct Server {
    handler: u64,
    served: Cell<u64>,
    open: Cell<usize>,
    max: u64,
    max_body: usize,
    stop: Notify,
    asynchronous: bool,
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve(port: u64, handler: u64) -> u64 {
    effect(serve_code, &[port, handler])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_serve_async(port: u64, handler: u64) -> u64 {
    effect(serve_async_code, &[port, handler])
}

extern "C-unwind" fn serve_code(f: u64, _: u64) -> u64 {
    unsafe { serve(f, false) }
    UNIT
}

extern "C-unwind" fn serve_async_code(f: u64, _: u64) -> u64 {
    unsafe { serve(f, true) }
    UNIT
}

/// Serves on 127.0.0.1 until this worker has answered `PURSC_MAX_REQUESTS` requests (forever when unset), and no
/// connection of it is still open.
///
/// With N workers, all N listeners are bound with SO_REUSEPORT before the first fork, so the port never closes
/// and the kernel spreads new connections over the live listeners by hash. Forking is safe here because the
/// program thread is the only thread that allocates or prints, and the main thread only waits in join, so no
/// lock is held by a thread the child lacks. The event loop must not exist yet, since its epoll instance would be
/// shared with the children. Each child keeps its own listener, serves, reports its stats and exits, so it never
/// returns into the program. The parent is worker 0 and returns once every worker is reaped.
unsafe fn serve(f: u64, asynchronous: bool) {
    let port = (cap(f, 0) as i64 >> 1) as u16;
    let host: std::net::IpAddr = std::env::var("PURSC_HOST").ok().and_then(|s| s.parse().ok()).unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let max = std::env::var("PURSC_MAX_REQUESTS").ok().and_then(|n| n.parse().ok()).unwrap_or(u64::MAX);
    let max_body = std::env::var("PURSC_MAX_BODY").ok().and_then(|n| n.parse().ok()).unwrap_or(10 * 1024 * 1024);
    let server = Rc::new(Server { handler: cap(f, 1), served: Cell::new(0), open: Cell::new(0), max, max_body, stop: Notify::new(), asynchronous });
    let n = workers();
    if n > 1 && started() {
        eprintln!("[pursc] start async work after serve, not before: workers fork from the program's thread");
        std::process::exit(1)
    }
    let mut listeners = match (0..n).map(|_| listener(host, port, n > 1)).collect::<io::Result<Vec<_>>>() {
        Ok(l) => l,
        Err(e) => crate::throw(&format!("serve: cannot listen on {host}:{port}: {e}")),
    };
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
    let mine = listeners.swap_remove(me);
    listeners.clear();
    if me > 0 { become_worker(parent) }
    if n > 1 { rt_trace_after_fork(me as u64); }
    let watcher = (me == 0 && n > 1).then(|| { stop_on_signal(); thread::spawn(move || watch(n - 1)) });
    run(server, mine);
    if me > 0 { rt_report_stats(); std::process::exit(0) }
    if let Some(w) = watcher { let _ = w.join(); }
}

/// Workers to run: `PURSC_WORKERS`, else one per core, within 1..=MAX_WORKERS. Only Linux forks: elsewhere the
/// server stays a single process.
fn workers() -> usize {
    if !cfg!(target_os = "linux") { return 1 }
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    std::env::var("PURSC_WORKERS").ok().and_then(|n| n.parse().ok()).unwrap_or(cores).clamp(1, MAX_WORKERS)
}

/// A listener on `host:port`. SO_REUSEPORT is set only with several workers, so a single server still refuses
/// to share its port with another process.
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

/// First step in a forked worker: it dies with the parent's thread, and it counts its own cells from here on.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
unsafe fn become_worker(parent: i32) {
    #[cfg(target_os = "linux")]
    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) != 0 || libc::getppid() != parent { std::process::exit(1) }
    rt_stats_from_here();
}

fn stop_on_signal() {
    for sig in [libc::SIGINT, libc::SIGTERM] { unsafe { libc::signal(sig, on_signal as *const () as libc::sighandler_t) }; }
}

/// Forwards the signal to the workers, waits for them, and exits. Only async-signal-safe calls are made.
extern "C-unwind" fn on_signal(sig: libc::c_int) {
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

fn run(server: Rc<Server>, listener: StdListener) { block_on(accept(listener, server)) }

async fn accept(listener: StdListener, server: Rc<Server>) {
    let listener = TcpListener::from_std(listener).expect("listening");
    loop {
        tokio::select! {
            conn = listener.accept() => {
                let Ok((stream, _)) = conn else { continue };
                let _ = stream.set_nodelay(true);
                let server = server.clone();
                server.open.set(server.open.get() + 1);
                spawn_local(async move {
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service_fn(|req| request(server.clone(), req))).await;
                    server.open.set(server.open.get() - 1);
                    if server.served.get() >= server.max && server.open.get() == 0 { server.stop.notify_one() }
                });
            }
            _ = server.stop.notified() => return,
        }
    }
}

/// Reads the body (capped at `server.max_body`), then answers. The request that reaches `max` closes its connection.
async fn request(server: Rc<Server>, req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let trace_on = unsafe { rt_trace_enabled() != 0 };
    let t0 = trace_on.then(std::time::Instant::now);
    let (parts, body) = req.into_parts();
    let body = match http_body_util::Limited::new(body, server.max_body).collect().await {
        Ok(c) => c.to_bytes(),
        Err(e) if e.downcast_ref::<http_body_util::LengthLimitError>().is_some() => {
            return Ok(respond(413, vec![], b"Payload Too Large".to_vec(), false))
        }
        Err(_) => return Ok(respond(400, vec![], vec![], false)),
    };
    let served = server.served.get() + 1;
    server.served.set(served);
    let (method, path, query) = (parts.method.as_str(), parts.uri.path(), parts.uri.query().unwrap_or(""));
    if trace_on {
        unsafe { rt_trace_http_start(served, method.as_ptr(), method.len() as u64, path.as_ptr(), path.len() as u64, u64::from(server.asynchronous)) };
    }
    let (status, headers, out) = if server.asynchronous {
        match unsafe { call_async(&server, method, path, query, &parts.headers, &body) } {
            Ok(out) => out,
            Err((id, rx)) => {
                struct DropResponder(i64);
                impl Drop for DropResponder {
                    fn drop(&mut self) { unsafe { RESPONDERS.remove(&self.0); } }
                }
                let _guard = DropResponder(id);
                rx.await.unwrap_or((500, vec![], b"Internal Server Error".to_vec()))
            }
        }
    } else {
        unsafe { call(&server, method, path, query, &parts.headers, &body) }
    };
    if served == server.max { drain_pool() }
    if let Some(start) = t0 {
        unsafe { rt_trace_http_end(served, status as u64, start.elapsed().as_nanos() as u64) };
    }
    Ok(respond(status, headers, out, served == server.max))
}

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

/// Runs the handler with a respond callback. A handler that answers before it returns gives its response
/// directly; otherwise the response comes later, and the connection waits for it.
unsafe fn call_async(server: &Server, method: &str, path: &str, query: &str, headers: &hyper::HeaderMap, body: &[u8]) -> Result<Out, (i64, oneshot::Receiver<Out>)> {
    let req = request_record(method, path, query, headers, body);
    let id = NEXT_ID + 1;
    NEXT_ID = id;
    RESPONDERS.insert(id, Responder::Open);
    let respond = Own(effect(respond_code, &[imm(id)]));
    inc(server.handler);
    let (mut f, mut eff, mut res) = (0u64, 0u64, 0u64);
    let ok = rt_try_apply(server.handler, req, &mut f) == 1
        && rt_try_apply(f, respond.into_raw(), &mut eff) == 1
        && rt_try_apply(eff, UNIT, &mut res) == 1;
    if !ok {
        RESPONDERS.remove(&id);
        return Ok((500, vec![], b"Internal Server Error".to_vec()));
    }
    dec(res);
    match RESPONDERS.remove(&id) {
        Some(Responder::Done(out)) => Ok(out),
        _ => {
            let (tx, rx) = oneshot::channel();
            RESPONDERS.insert(id, Responder::Waiting(tx));
            Err((id, rx))
        }
    }
}

extern "C-unwind" fn respond_code(f: u64, res: u64) -> u64 {
    unsafe {
        let res = Own(res);
        effect(respond_eff, &[cap(f, 0), res.raw()])
    }
}

extern "C-unwind" fn respond_eff(f: u64, _: u64) -> u64 {
    unsafe {
        let id = cap(f, 0) as i64 >> 1;
        match RESPONDERS.get(&id) {
            Some(Responder::Open) => { RESPONDERS.insert(id, Responder::Done(response(cap(f, 1)))); }
            Some(Responder::Waiting(_)) => {
                if let Some(Responder::Waiting(tx)) = RESPONDERS.remove(&id) { let _ = tx.send(response(cap(f, 1))); }
            }
            _ => {}
        }
        UNIT
    }
}

/// Reads status, headers and body of a response record, which is borrowed.
unsafe fn response(res: u64) -> Out {
    let [_, _, _, b, st, hs, nm, vl] = LABELS;
    let status = (field(res, st) as i64 >> 1) as u16;
    let headers = elems(field(res, hs)).iter().map(|&h| (utf8(field(h, nm)).to_vec(), utf8(field(h, vl)).to_vec())).collect();
    (status, headers, utf8(field(res, b)).to_vec())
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

/// `fetchText url`, with `ok` and `err` taking the body or the failure message as strings.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_fetch_text(url: u64, ok: u64, err: u64) -> u64 { effect(fetch_code, &[url, ok, err]) }

extern "C-unwind" fn fetch_code(f: u64, _: u64) -> u64 {
    unsafe {
        let url = text(cap(f, 0));
        let (ok, err) = (Own::share(cap(f, 1)), Own::share(cap(f, 2)));
        let timeout_ms = std::env::var("PURSC_FETCH_TIMEOUT_MS").ok().and_then(|n| n.parse().ok()).unwrap_or(30_000u64);
        spawn(async move {
            let res = match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), fetch_text(&url, timeout_ms)).await {
                Ok(r) => r,
                Err(_) => Err("request timed out".to_string()),
            };
            let (k, text) = match res {
                Ok(body) => (ok, body),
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
    effect(fetch_req_code, &[method, url, headers, body, ok, err])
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
        let timeout_ms = std::env::var("PURSC_FETCH_TIMEOUT_MS").ok().and_then(|n| n.parse().ok()).unwrap_or(30_000u64);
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
                            let resp = build_response(status, &out_headers, &out_body);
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

async fn do_fetch(
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    timeout_ms: u64,
) -> Result<(u16, Vec<(String, String)>, Vec<u8>), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("only http:// and https:// URLs are supported".to_string());
    }
    let timeout = std::time::Duration::from_millis(timeout_ms);
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build();
        let agent: ureq::Agent = cfg.into();
        let mut builder = ureq::http::Request::builder().method(method.as_str()).uri(&url);
        for (k, v) in headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let mut resp = if body.is_empty() && matches!(method.as_str(), "GET" | "HEAD" | "DELETE" | "OPTIONS") {
            let req = builder.body(()).map_err(|e| e.to_string())?;
            agent.run(req).map_err(|e| e.to_string())?
        } else {
            let req = builder.body(body).map_err(|e| e.to_string())?;
            agent.run(req).map_err(|e| e.to_string())?
        };
        let status = resp.status().as_u16();
        let out_headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|vs| (k.as_str().to_string(), vs.to_string())))
            .collect();
        let mut out_body = Vec::new();
        resp.body_mut().as_reader().take(64 * 1024 * 1024).read_to_end(&mut out_body).map_err(|e| e.to_string())?;
        Ok((status, out_headers, out_body))
    })
    .await
    .map_err(|e| e.to_string())?
}

unsafe fn build_response(status: u16, headers: &[(String, String)], body: &[u8]) -> u64 {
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
    *res.add(6) = new_str(&[body]);
    res as u64
}

type Sender = client::SendRequest<Empty<Bytes>>;

/// Keep-alive connections of this process's `fetchText`, by address. Idle ones only: a connection in use is taken out.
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
async fn fetch_text(url: &str, timeout_ms: u64) -> Result<Vec<u8>, String> {
    if url.starts_with("https://") {
        let url = url.to_string();
        let timeout = std::time::Duration::from_millis(timeout_ms);
        return tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let cfg = ureq::Agent::config_builder().timeout_global(Some(timeout)).build();
            let agent: ureq::Agent = cfg.into();
            let mut body = agent.get(&url).call().map_err(|e| e.to_string())?.into_body();
            let mut out = Vec::new();
            body.as_reader().take(64 * 1024 * 1024).read_to_end(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    let (host, addr, path) = parse_http_url(url)?;
    if let Some(mut sender) = idle(&addr) {
        if let Ok(res) = get(&mut sender, &host, &path).await { return body(&addr, sender, res).await }
    }
    let mut sender = connect(&addr).await?;
    let res = get(&mut sender, &host, &path).await?;
    body(&addr, sender, res).await
}

async fn connect(addr: &str) -> Result<Sender, String> {
    let stream = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let (sender, conn) = client::handshake(TokioIo::new(stream)).await.map_err(|e| e.to_string())?;
    spawn_local(async move { let _ = conn.await; });
    Ok(sender)
}

async fn get(sender: &mut Sender, host: &str, path: &str) -> Result<Response<Incoming>, String> {
    let req = Request::get(path).header(HOST, host).body(Empty::<Bytes>::new()).map_err(|e| e.to_string())?;
    sender.ready().await.map_err(|e| e.to_string())?;
    sender.send_request(req).await.map_err(|e| e.to_string())
}

async fn body(addr: &str, sender: Sender, res: Response<Incoming>) -> Result<Vec<u8>, String> {
    let body = res.into_body().collect().await.map_err(|e| e.to_string())?.to_bytes();
    release(addr, sender);
    Ok(body.to_vec())
}

#[cfg(test)]
mod tests {
    use super::parse_http_url;

    #[test]
    fn parse_http_urls() {
        assert_eq!(parse_http_url("http://example.com").unwrap(), ("example.com".into(), "example.com:80".into(), "/".into()));
        assert_eq!(parse_http_url("http://host?q=1").unwrap(), ("host".into(), "host:80".into(), "/?q=1".into()));
        assert_eq!(parse_http_url("http://[::1]:8080/p").unwrap(), ("[::1]:8080".into(), "[::1]:8080".into(), "/p".into()));
    }
}
