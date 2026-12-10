//! `Pursc.HTTP.Workers`: messages between the workers of a server. With N > 1 workers, each worker holds one end of
//! a socket pair whose other end is the hub, a thread of the parent that only forwards frames: a publish goes to
//! every other worker, a call to worker 0, which owns the services, and a reply back to the caller. No PureScript
//! value crosses a process: a frame carries the encoded string, and the receiver builds its own. With one worker,
//! or before `serve`, there is no hub, and everything stays in the process.
//!
//! A frame is `[len u32][kind u8][peer u16][body]`, where `len` counts what follows it. A name in a body is
//! prefixed with its u32 length. `peer` is the caller of a CALL as the hub forwards it, and the worker a REPLY goes to.
use super::*;
use crate::http::run_callback;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::os::unix::net::UnixStream as StdUnix;
use std::rc::Rc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::UnixStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

const PUB: u8 = 0;
const CALL: u8 = 1;
const REPLY: u8 = 2;

static mut SUBS: BTreeMap<Vec<u8>, Vec<(i64, Own)>> = BTreeMap::new();
static mut SERVICES: BTreeMap<Vec<u8>, Own> = BTreeMap::new();
/// `leader` effects registered before `serve`, run by worker 0 when it starts.
static mut LEADERS: Vec<Own> = Vec::new();
/// The `err` and `ok` callbacks of the calls sent to worker 0, by call id.
static mut PENDING: BTreeMap<u64, (Own, Own)> = BTreeMap::new();
static mut HUB: Option<UnboundedSender<Vec<u8>>> = None;
static mut STOP: Option<oneshot::Sender<()>> = None;
static mut NEXT: i64 = 0;
/// This process's worker index, once it serves.
static mut ME: Option<usize> = None;

fn frame(kind: u8, peer: u16, parts: &[&[u8]]) -> Vec<u8> {
    let len = 3 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut f = Vec::with_capacity(4 + len);
    f.extend_from_slice(&(len as u32).to_le_bytes());
    f.push(kind);
    f.extend_from_slice(&peer.to_le_bytes());
    for p in parts { f.extend_from_slice(p) }
    f
}

fn u32_at(b: &[u8]) -> usize { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize }

fn peer(f: &[u8]) -> usize { u16::from_le_bytes([f[5], f[6]]) as usize }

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
async fn write_frames<T: AsRef<[u8]>>(mut w: OwnedWriteHalf, mut rx: UnboundedReceiver<T>) {
    let mut buf = Vec::new();
    while let Some(f) = rx.recv().await {
        buf.clear();
        buf.extend_from_slice(f.as_ref());
        while let Ok(g) = rx.try_recv() { buf.extend_from_slice(g.as_ref()) }
        if w.write_all(&buf).await.is_err() { break }
    }
}

fn split(end: StdUnix) -> Option<(BufReader<tokio::net::unix::OwnedReadHalf>, OwnedWriteHalf)> {
    end.set_nonblocking(true).ok()?;
    let (r, w) = UnixStream::from_std(end).ok()?.into_split();
    Some((BufReader::new(r), w))
}

/// The socket pairs of `n` workers, none for one: the hub's end and the worker's end of each. Made before the fork.
pub(crate) fn links(n: usize) -> Vec<(StdUnix, StdUnix)> {
    if n < 2 { return vec![] }
    (0..n).map(|_| StdUnix::pair().unwrap_or_else(|e| throw(&format!("serve: {e}")))).collect()
}

/// After the fork: worker `me`'s own end. The parent also starts the hub on the hub's ends; every other end closes.
pub(crate) fn link(me: usize, links: Vec<(StdUnix, StdUnix)>) -> Option<StdUnix> {
    let mut mine = None;
    let mut hub = vec![];
    for (i, (h, w)) in links.into_iter().enumerate() {
        if i == me { mine = Some(w) }
        if me == 0 { hub.push(h) }
    }
    if !hub.is_empty() { std::thread::spawn(move || run_hub(hub)); }
    mine
}

type Outs = Rc<RefCell<Vec<Option<UnboundedSender<Rc<[u8]>>>>>>;

/// Forwards frames between the workers until every worker is gone.
fn run_hub(ends: Vec<StdUnix>) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_io().build() else { return };
    let _rt = rt.enter();
    let local = tokio::task::LocalSet::new();
    let outs: Outs = Rc::new(RefCell::new(vec![]));
    for (i, end) in ends.into_iter().enumerate() {
        let Some((r, w)) = split(end) else { return };
        let (tx, rx) = unbounded_channel();
        outs.borrow_mut().push(Some(tx));
        local.spawn_local(write_frames(w, rx));
        local.spawn_local(route(i, r, outs.clone()));
    }
    rt.block_on(local);
}

async fn route(me: usize, mut r: impl AsyncRead + Unpin, outs: Outs) {
    let send = |to: usize, f: Rc<[u8]>| outs.borrow().get(to).and_then(|o| o.as_ref()).is_some_and(|o| o.send(f).is_ok());
    while let Some(mut f) = read_frame(&mut r).await {
        match f[4] {
            PUB => {
                let f: Rc<[u8]> = f.into();
                for to in (0..outs.borrow().len()).filter(|&to| to != me) { send(to, f.clone()); }
            }
            CALL => {
                f[5..7].copy_from_slice(&(me as u16).to_le_bytes());
                let id = f[7..15].to_vec();
                if !send(0, f.into()) { send(me, frame(REPLY, 0, &[&id, &[0], b"call: worker 0, which runs the services, has stopped"]).into()); }
            }
            _ => { send(peer(&f), f.into()); }
        }
    }
    outs.borrow_mut()[me] = None;
}

/// Starts worker `me`: its end of the hub, if there are several workers, and, in worker 0, the `leader` effects.
pub(crate) unsafe fn start(me: usize, link: Option<StdUnix>) {
    ME = Some(me);
    if let Some(end) = link {
        let (tx, rx) = unbounded_channel();
        HUB = Some(tx);
        let (stop, mut stopped) = oneshot::channel();
        STOP = Some(stop);
        spawn(async move {
            let Some((mut r, w)) = split(end) else { return unsafe { lost() } };
            spawn(write_frames(w, rx));
            loop {
                tokio::select! {
                    f = read_frame(&mut r) => match f {
                        Some(f) => unsafe { receive(&f) },
                        None => break,
                    },
                    _ = &mut stopped => break,
                }
            }
            unsafe { lost() }
        });
    }
    if me == 0 && !LEADERS.is_empty() {
        let ks = std::mem::take(&mut LEADERS);
        spawn(async move { for k in ks { unsafe { run_callback(k.raw(), &[]) } } });
    }
}

/// The parent's server has stopped: its subscriptions and services end with it.
pub(crate) unsafe fn stop() {
    if let Some(s) = STOP.take() { let _ = s.send(()); }
    SUBS.clear();
    SERVICES.clear();
}

/// The hub is gone: calls still waiting fail.
unsafe fn lost() {
    HUB = None;
    for (_, (err, _)) in std::mem::take(&mut PENDING) {
        run_callback(err.raw(), &[new_str(&[b"call: the server has stopped"])]);
    }
}

unsafe fn receive(f: &[u8]) {
    let body = &f[7..];
    match f[4] {
        PUB => {
            let (ch, data) = named(body);
            deliver(ch, Own(new_str(&[data])));
        }
        CALL => {
            let (svc, data) = named(&body[8..]);
            let out = match answer(svc, new_str(&[data])) {
                Ok(s) => frame(REPLY, peer(f) as u16, &[&body[..8], &[1], &utf8(s.raw())]),
                Err(e) => frame(REPLY, peer(f) as u16, &[&body[..8], &[0], e.as_bytes()]),
            };
            send(out);
        }
        _ => {
            let id = u64::from_le_bytes(body[..8].try_into().expect("call id"));
            if let Some((err, ok)) = PENDING.remove(&id) {
                run_callback(if body[8] == 1 { ok.raw() } else { err.raw() }, &[new_str(&[&body[9..]])]);
            }
        }
    }
}

unsafe fn send(f: Vec<u8>) -> bool { HUB.as_ref().is_some_and(|tx| tx.send(f).is_ok()) }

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
    if HUB.is_some() { send(frame(PUB, 0, &[&len_of(&ch), &ch, &utf8(data)])); }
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
    if send(frame(CALL, 0, &[&id.to_le_bytes(), &len_of(&name), &name, &utf8(req)])) {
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
