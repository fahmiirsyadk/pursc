//! `Pursc.HTTP.Workers`: messages between the workers of a server. With N > 1 workers, every other worker holds one
//! end of a socket pair whose other end is in worker 0, the parent, whose event loop is the hub: it answers the calls
//! to its services itself, and forwards a publish it receives to the other workers. A call is one round trip and a
//! publish two hops. No PureScript value crosses a process: a frame carries the encoded string, and the receiver
//! builds its own. With one worker, or before `serve`, there are no sockets, and everything stays in the process.
//!
//! A frame is `[len u32][kind u8][body]`, where `len` counts what follows it. A name in a body is prefixed with its
//! u32 length.
use super::*;
use crate::http::run_callback;
use std::collections::BTreeMap;
use std::os::unix::net::UnixStream as StdUnix;
use std::rc::Rc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::UnixStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;

const PUB: u8 = 0;
const CALL: u8 = 1;
const REPLY: u8 = 2;

type Frame = Rc<Vec<u8>>;

static mut SUBS: BTreeMap<Vec<u8>, Vec<(i64, Own)>> = BTreeMap::new();
static mut SERVICES: BTreeMap<Vec<u8>, Own> = BTreeMap::new();
/// `leader` effects registered before `serve`, run by worker 0 when it starts.
static mut LEADERS: Vec<Own> = Vec::new();
/// The `err` and `ok` callbacks of the calls sent to worker 0, by call id.
static mut PENDING: BTreeMap<u64, (Own, Own)> = BTreeMap::new();
/// The writers to the other end of each link: every other worker in worker 0, worker 0 in the others.
static mut PEERS: Vec<Option<UnboundedSender<Frame>>> = Vec::new();
/// Dropped when the parent's server stops, which ends its readers.
static mut STOP: Option<watch::Sender<()>> = None;
static mut NEXT: i64 = 0;
/// This process's worker index, once it serves.
static mut ME: Option<usize> = None;

fn frame(kind: u8, parts: &[&[u8]]) -> Frame {
    let len = 1 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut f = Vec::with_capacity(4 + len);
    f.extend_from_slice(&(len as u32).to_le_bytes());
    f.push(kind);
    for p in parts { f.extend_from_slice(p) }
    Rc::new(f)
}

fn u32_at(b: &[u8]) -> usize { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize }

/// A length-prefixed name and the rest of the body.
fn named(b: &[u8]) -> (&[u8], &[u8]) {
    let n = u32_at(b);
    (&b[4..4 + n], &b[4 + n..])
}

/// A whole frame, length included, or `None` once the other end is gone.
async fn read_frame(r: &mut (impl AsyncRead + Unpin)) -> Option<Vec<u8>> {
    let mut f = vec![0u8; 4];
    r.read_exact(&mut f).await.ok()?;
    f.resize(4 + u32_at(&f), 0);
    r.read_exact(&mut f[4..]).await.ok()?;
    Some(f)
}

/// Writes the queued frames, all that are waiting in one write.
async fn write_frames(mut w: OwnedWriteHalf, mut rx: UnboundedReceiver<Frame>) {
    let mut buf = Vec::new();
    while let Some(f) = rx.recv().await {
        buf.clear();
        buf.extend_from_slice(&f);
        while let Ok(g) = rx.try_recv() { buf.extend_from_slice(&g) }
        if w.write_all(&buf).await.is_err() { break }
    }
}

/// The socket pairs between worker 0 and each other worker, none for one worker. Made before the fork.
pub(crate) fn links(n: usize) -> Vec<(StdUnix, StdUnix)> {
    (1..n).map(|_| StdUnix::pair().unwrap_or_else(|e| throw(&format!("serve: {e}")))).collect()
}

/// After the fork, worker `me`'s ends: all the first ends in worker 0, its own pair's second end in another
/// worker. Every other end closes.
pub(crate) fn link(me: usize, links: Vec<(StdUnix, StdUnix)>) -> Vec<StdUnix> {
    links.into_iter().enumerate().filter_map(|(i, (a, b))| if me == 0 { Some(a) } else if i + 1 == me { Some(b) } else { None }).collect()
}

/// Starts worker `me` on its links, and, in worker 0, the `leader` effects.
pub(crate) unsafe fn start(me: usize, links: Vec<StdUnix>) {
    ME = Some(me);
    let (stop, _) = watch::channel(());
    for (i, end) in links.into_iter().enumerate() {
        let (tx, rx) = unbounded_channel();
        PEERS.push(Some(tx));
        let mut stopped = stop.subscribe();
        spawn(async move {
            let Ok((r, w)) = end.set_nonblocking(true).and_then(|_| UnixStream::from_std(end)).map(UnixStream::into_split) else { return unsafe { lost(i) } };
            spawn(write_frames(w, rx));
            let mut r = BufReader::new(r);
            loop {
                tokio::select! {
                    f = read_frame(&mut r) => match f {
                        Some(f) => unsafe { receive(i, f) },
                        None => break,
                    },
                    _ = stopped.changed() => break,
                }
            }
            unsafe { lost(i) }
        });
    }
    STOP = Some(stop);
    if me == 0 && !LEADERS.is_empty() {
        let ks = std::mem::take(&mut LEADERS);
        spawn(async move { for k in ks { unsafe { run_callback(k.raw(), &[]) } } });
    }
}

/// The parent's server has stopped: its links close, and its subscriptions and services end with it.
pub(crate) unsafe fn stop() {
    STOP = None;
    SUBS.clear();
    SERVICES.clear();
}

/// Link `i` is gone. In a worker other than 0, that is its only link, and the calls still waiting fail.
unsafe fn lost(i: usize) {
    PEERS[i] = None;
    for (_, (err, _)) in std::mem::take(&mut PENDING) {
        run_callback(err.raw(), &[new_str(&[b"call: the server has stopped"])]);
    }
}

/// A frame from link `from`. Worker 0 forwards a publish to its other links before delivering it here.
unsafe fn receive(from: usize, f: Vec<u8>) {
    let f = Rc::new(f);
    let body = &f[5..];
    match f[4] {
        PUB => {
            if ME == Some(0) {
                for to in (0..PEERS.len()).filter(|&to| to != from) { send(to, f.clone()); }
            }
            let (ch, data) = named(body);
            deliver(ch, Own(new_str(&[data])));
        }
        CALL => {
            let (svc, data) = named(&body[8..]);
            let reply = match answer(svc, new_str(&[data])) {
                Ok(s) => frame(REPLY, &[&body[..8], &[1], &utf8(s.raw())]),
                Err(e) => frame(REPLY, &[&body[..8], &[0], e.as_bytes()]),
            };
            send(from, reply);
        }
        _ => {
            let id = u64::from_le_bytes(body[..8].try_into().expect("call id"));
            if let Some((err, ok)) = PENDING.remove(&id) {
                run_callback(if body[8] == 1 { ok.raw() } else { err.raw() }, &[new_str(&[&body[9..]])]);
            }
        }
    }
}

unsafe fn send(to: usize, f: Frame) -> bool { PEERS.get(to).and_then(|p| p.as_ref()).is_some_and(|tx| tx.send(f).is_ok()) }

/// Runs this process's subscribers of `ch` on `s`. A subscriber that subscribes or unsubscribes meanwhile changes
/// the next message's subscribers, not this one's.
unsafe fn deliver(ch: &[u8], s: Own) {
    let Some(subs) = SUBS.get(ch) else { return };
    let ks: Vec<Own> = subs.iter().map(|(_, k)| Own::share(k.raw())).collect();
    for k in ks {
        inc(s.raw());
        run_callback(k.raw(), &[s.raw()]);
    }
}

/// Runs service `name` on the request `req`, which is consumed.
unsafe fn answer(name: &[u8], req: u64) -> Result<Own, String> {
    let name = String::from_utf8_lossy(name);
    let Some(h) = SERVICES.get(name.as_bytes()) else {
        dec(req);
        return Err(format!("call: no service '{name}'"));
    };
    inc(h.raw());
    let (mut eff, mut res) = (0, 0);
    if rt_try_apply(h.raw(), req, &mut eff) == 1 && rt_try_apply(eff, UNIT, &mut res) == 1 { Ok(Own(res)) } else { Err(format!("call: service '{name}' threw")) }
}

fn len_of(b: &[u8]) -> [u8; 4] { (b.len() as u32).to_le_bytes() }

crate::effect_fn!(rt_workers_publish, publish_code(ch, data) {
    let ch = utf8(ch);
    if !PEERS.is_empty() {
        let f = frame(PUB, &[&len_of(&ch), &ch, &utf8(data)]);
        for to in 0..PEERS.len() { send(to, f.clone()); }
    }
    deliver(&ch, Own::share(data));
    UNIT
});

crate::effect_fn!(rt_workers_subscribe, subscribe_code(ch, k) {
    NEXT += 1;
    SUBS.entry(utf8(ch).to_vec()).or_default().push((NEXT, Own::share(k)));
    effect(unsubscribe_code, &[ch, imm(NEXT)])
});

extern "C-unwind" fn unsubscribe_code(f: u64, _: u64) -> u64 {
    unsafe {
        let ch = utf8(cap(f, 0));
        let id = cap(f, 1) as i64 >> 1;
        if let Some(subs) = SUBS.get_mut(&*ch) {
            subs.retain(|(i, _)| *i != id);
            if subs.is_empty() { SUBS.remove(&*ch); }
        }
    }
    UNIT
}

crate::effect_fn!(rt_workers_provide, provide_code(name, h) {
    SERVICES.insert(utf8(name).to_vec(), Own::share(h));
    UNIT
});

crate::effect_fn!(rt_workers_call, call_code(name, req, err, ok) {
    let name = utf8(name);
    if ME.unwrap_or(0) == 0 {
        match answer(&name, Own::share(req).into_raw()) {
            Ok(s) => run_callback(ok, &[s.into_raw()]),
            Err(e) => run_callback(err, &[new_str(&[e.as_bytes()])]),
        }
        return UNIT;
    }
    NEXT += 1;
    let id = NEXT as u64;
    if send(0, frame(CALL, &[&id.to_le_bytes(), &len_of(&name), &name, &utf8(req)])) {
        PENDING.insert(id, (Own::share(err), Own::share(ok)));
    } else {
        run_callback(err, &[new_str(&[b"call: the server has stopped"])]);
    }
    UNIT
});

crate::effect_fn!(rt_workers_leader, leader_code(k) {
    match ME {
        None => LEADERS.push(Own::share(k)),
        Some(0) => run_callback(k, &[]),
        Some(_) => {}
    }
    UNIT
});
