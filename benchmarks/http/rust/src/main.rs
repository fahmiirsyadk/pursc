use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::CONTENT_TYPE;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::rc::Rc;
use tokio::net::TcpListener;

enum Tree {
    E,
    T(Rc<Tree>, i32, Rc<Tree>),
}

fn ins(x: i32, t: &Rc<Tree>) -> Rc<Tree> {
    match &**t {
        Tree::E => Rc::new(Tree::T(Rc::clone(t), x, Rc::clone(t))),
        Tree::T(l, y, r) => {
            if x < *y {
                Rc::new(Tree::T(ins(x, l), *y, Rc::clone(r)))
            } else if x > *y {
                Rc::new(Tree::T(Rc::clone(l), *y, ins(x, r)))
            } else {
                Rc::clone(t)
            }
        }
    }
}

fn size(t: &Tree) -> usize {
    match t {
        Tree::E => 0,
        Tree::T(l, _, r) => 1 + size(l) + size(r),
    }
}

fn work_body() -> String {
    let mut acc = Rc::new(Tree::E);
    for n in (1..=2000).rev() {
        acc = ins((n * 7919) % 10007, &acc);
    }
    format!("{{\"size\":{}}}", size(&acc))
}

async fn handle(req: Request<Incoming>) -> Result<Response<Full<Bytes>>, Infallible> {
    let body = if req.uri().path() == "/work" {
        Bytes::from(work_body())
    } else {
        Bytes::from_static(b"Hello, World!")
    };
    let resp = Response::builder()
        .status(200)
        .header(CONTENT_TYPE, "text/plain")
        .body(Full::new(body))
        .unwrap();
    Ok(resp)
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let addr: SocketAddr = "127.0.0.1:8080".parse().unwrap();
    let listener = TcpListener::bind(addr).await.unwrap();
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let _ = http1::Builder::new()
                .serve_connection(io, service_fn(handle))
                .await;
        });
    }
}
