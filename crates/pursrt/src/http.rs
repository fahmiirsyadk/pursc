//! `Pursc.HTTP.serve`: an HTTP/1 server on hyper, driven by tokio's current-thread runtime on the program's
//! thread. Only that thread touches PureScript values: a request is read off the socket, turned into a
//! record and handled synchronously, and its response is copied out before the connection task awaits again.
use crate::{bytes, cap, dec, effect, elems, fields, inc, new_str, rt_alloc, rt_apply, UNIT};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::CONNECTION;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::cell::Cell;
use std::convert::Infallible;
use std::rc::Rc;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::{spawn_local, LocalSet};

const REC: u64 = 0xFFFE;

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

/// Serves on 127.0.0.1 until `PURSC_MAX_REQUESTS` requests have been answered (forever when unset).
extern "C" fn serve_code(f: u64, _: u64) -> u64 {
    unsafe {
        let port = (cap(f, 0) as i64 >> 1) as u16;
        let max = std::env::var("PURSC_MAX_REQUESTS").ok().and_then(|n| n.parse().ok()).unwrap_or(u64::MAX);
        let server = Rc::new(Server { handler: cap(f, 1), labels: std::array::from_fn(|i| cap(f, 2 + i)), served: Cell::new(0), max, stop: Notify::new() });
        let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().expect("tokio runtime");
        rt.block_on(LocalSet::new().run_until(accept(port, server)));
    }
    UNIT
}

async fn accept(port: u16, server: Rc<Server>) {
    let listener = TcpListener::bind(("127.0.0.1", port)).await.expect("binding the port");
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

/// Reads the body, then answers synchronously. The request that reaches `max` closes its connection, so
/// the accept loop can stop once that connection has been written.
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
