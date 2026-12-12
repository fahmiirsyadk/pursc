//! The dev loop under `pursc watch` and `pursc serve`: file-system notifications instead of polling, and restarts
//! that keep the server's listening socket open, so a request sent during a rebuild is answered by the old build
//! or the new one, never refused (see `crates/handoff.rs`).
use anyhow::{Context, Result};
use notify::{RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{BufRead, BufReader},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

mod handoff {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../handoff.rs"));
}

type Snapshot = BTreeMap<PathBuf, (u128, u64)>;

/// Changes to a project's sources: `snapshot` lists the files that matter, and a notification on the directories
/// that hold them wakes `wait`, which compares snapshots so that writes elsewhere (output/, bin/) are ignored.
/// Where notifications cannot be had, it polls every 250 ms as before.
pub struct Changes<F: Fn() -> Snapshot> {
    snapshot: F,
    last: Snapshot,
    events: Receiver<()>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl<F: Fn() -> Snapshot> Changes<F> {
    /// Watches `dirs` (recursively, where they exist) and the project directory itself, for its manifests.
    pub fn new(dir: &Path, dirs: &[PathBuf], snapshot: F) -> Self {
        let (tx, events) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            if e.is_ok() { let _ = tx.send(()); }
        })
        .ok()
        .and_then(|mut w| {
            w.watch(dir, RecursiveMode::NonRecursive).ok()?;
            for d in dirs.iter().filter(|d| d.is_dir()) { w.watch(d, RecursiveMode::Recursive).ok()?; }
            Some(w)
        });
        let last = snapshot();
        Changes { snapshot, last, events, _watcher: watcher }
    }

    /// Waits until the sources differ from the last snapshot and returns the files added, removed or changed, or
    /// None once `timeout` passes.
    pub fn wait(&mut self, timeout: Option<Duration>) -> Option<Vec<PathBuf>> {
        let start = Instant::now();
        loop {
            let next = (self.snapshot)();
            if next != self.last {
                let changed = next.iter().filter(|(p, v)| self.last.get(*p) != Some(v)).map(|(p, _)| p)
                    .chain(self.last.keys().filter(|p| !next.contains_key(*p)))
                    .cloned().collect();
                self.last = next;
                return Some(changed);
            }
            let left = timeout.map(|t| t.saturating_sub(start.elapsed()));
            if left == Some(Duration::ZERO) { return None }
            let step = if self._watcher.is_some() { left.unwrap_or(Duration::from_secs(3600)) } else { left.unwrap_or(Duration::MAX).min(Duration::from_millis(250)) };
            match self.events.recv_timeout(step) {
                // An editor's save is often several events (a temporary file, a rename): take them together.
                Ok(()) => {
                    thread::sleep(Duration::from_millis(15));
                    while self.events.try_recv().is_ok() {}
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => thread::sleep(step.min(Duration::from_millis(250))),
            }
        }
    }
}

/// The listening sockets that builds of the program have bound, by address, and the pids that have started serving.
#[derive(Default)]
struct State {
    sockets: HashMap<String, OwnedFd>,
    serving: HashSet<u32>,
}

/// The running build of a `pursc watch run` or the API of `pursc serve`, restarted on each rebuild.
#[derive(Default)]
pub struct Program {
    child: Option<Child>,
    state: Arc<(Mutex<State>, Condvar)>,
}

impl Program {
    /// Runs `exe`, replacing the build that runs now. A build that serves HTTP is replaced without closing its
    /// socket: the new one starts first and takes the socket over, and once it serves, the old one is sent
    /// SIGTERM, so it stops accepting and finishes its open requests. Anything else is stopped first, as before.
    pub fn restart(&mut self, exe: &Path, args: &[String]) -> Result<()> {
        let old = self.child.take();
        let serving = old.as_ref().is_some_and(|c| self.state.0.lock().unwrap().serving.contains(&c.id()));
        if !serving { if let Some(c) = old { kill(c) } return self.spawn(exe, args) }
        self.spawn(exe, args)?;
        let pid = self.child.as_ref().map_or(0, Child::id);
        let start = Instant::now();
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap();
        // Until the new build serves, exits (it may have failed at startup) or a minute passes.
        while !st.serving.contains(&pid) && start.elapsed() < Duration::from_secs(60) {
            st = cv.wait_timeout(st, Duration::from_millis(50)).unwrap().0;
            if self.child.as_mut().is_some_and(|c| c.try_wait().ok().flatten().is_some()) { break }
        }
        drop(st);
        if let Some(c) = old { retire(c) }
        Ok(())
    }

    /// Stops the running build.
    pub fn stop(&mut self) {
        if let Some(c) = self.child.take() { kill(c) }
    }

    fn spawn(&mut self, exe: &Path, args: &[String]) -> Result<()> {
        let (ours, theirs) = UnixStream::pair()?;
        let fd = theirs.into_raw_fd();
        unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
        let child = Command::new(exe).args(args).env("PURSC_HANDOFF_FD", fd.to_string()).spawn();
        unsafe { libc::close(fd) };
        let child = child.with_context(|| format!("running {}", exe.display()))?;
        let (pid, state) = (child.id(), self.state.clone());
        thread::spawn(move || answer(ours, pid, &state));
        self.child = Some(child);
        Ok(())
    }
}

/// One build's side of the handoff: its `LISTEN` line, the socket it inherits or binds, and the news that it serves.
fn answer(sock: UnixStream, pid: u32, state: &(Mutex<State>, Condvar)) {
    let mut line = String::new();
    if BufReader::new(&sock).read_line(&mut line).unwrap_or(0) == 0 { return }
    // LISTEN <pid> <host> <port>
    let addr = line.split_whitespace().skip(2).collect::<Vec<_>>().join(" ");
    let fd = sock.as_raw_fd();
    let inherited = state.0.lock().unwrap().sockets.get(&addr).and_then(|s| s.try_clone().ok());
    let ok = match inherited {
        Some(s) => unsafe { handoff::send_fd(fd, b'Y', Some(s.as_raw_fd())).is_ok() },
        None => unsafe {
            handoff::send_fd(fd, b'N', None).is_ok()
                && match handoff::recv_fd(fd) {
                    Ok((b'B', Some(bound))) => {
                        state.0.lock().unwrap().sockets.insert(addr, OwnedFd::from_raw_fd(bound));
                        true
                    }
                    _ => false,
                }
        },
    };
    if ok {
        state.0.lock().unwrap().serving.insert(pid);
        state.1.notify_all();
    }
}

fn kill(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}

/// SIGTERM, so the build drains as it does in production, then SIGKILL if it is still there after 15 s.
fn retire(mut c: Child) {
    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
    thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            if c.try_wait().ok().flatten().is_some() { return }
            thread::sleep(Duration::from_millis(20));
        }
        kill(c);
    });
}

/// `purs ide server` beside `pursc watch`: it keeps every module's externs in memory, so rebuilding the one module
/// that changed takes about 100 ms where `purs compile` takes 350 (most of it reading the cache of 300 modules).
/// `rebuild` is only used when one existing module changed and its externs (its interface) stay the same, since
/// the modules that import it are then unchanged; anything else goes through `purs compile` as before.
pub struct Ide {
    server: Child,
    port: u16,
    out: PathBuf,
    /// The `load` of the externs, run in the background after each `purs compile` while the next edit is made.
    loading: Option<thread::JoinHandle<bool>>,
}

impl Ide {
    pub fn start(purs: &Path, dir: &Path, sources: &[PathBuf]) -> Option<Ide> {
        let port = std::net::TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port();
        let server = Command::new(purs)
            .current_dir(dir)
            .args(["ide", "server", "--log-level", "none", "--port", &port.to_string(), "--output-directory", "output"])
            .args(sources)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let mut ide = Ide { server, port, out: dir.join("output"), loading: None };
        ide.compiled();
        Some(ide)
    }

    /// One request and its JSON answer, retrying the connection while the server starts.
    fn call(port: u16, req: &str) -> Option<serde_json::Value> {
        use std::io::{Read, Write};
        let start = Instant::now();
        let mut conn = loop {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Ok(c) => break c,
                Err(_) if start.elapsed() < Duration::from_secs(10) => thread::sleep(Duration::from_millis(20)),
                Err(_) => return None,
            }
        };
        conn.write_all(req.as_bytes()).ok()?;
        conn.write_all(b"\n").ok()?;
        let mut answer = String::new();
        conn.read_to_string(&mut answer).ok()?;
        serde_json::from_str(&answer).ok()
    }

    /// After `purs compile`, the externs on disk are newer than the server's: it reloads them before its next rebuild.
    pub fn compiled(&mut self) {
        let port = self.port;
        self.loading = Some(thread::spawn(move || Ide::call(port, r#"{"command":"load"}"#).is_some_and(|r| r["resultType"] == "success")));
    }

    /// Rebuilds `changed` alone when it can. False means `purs compile` is needed: several files changed, a file
    /// is new, removed or not a module under `src/`, purs reported an error (purs compile prints it best), or the
    /// module's interface changed.
    pub fn rebuild(&mut self, changed: &[PathBuf]) -> bool {
        let [file] = changed else { return false };
        if file.extension().is_none_or(|e| e != "purs") { return false }
        let Ok(text) = std::fs::read_to_string(file) else { return false };
        let Some(module) = text.lines().find_map(|l| l.strip_prefix("module ")).and_then(|l| l.split_whitespace().next()) else { return false };
        let externs = self.out.join(module).join("externs.cbor");
        let Ok(before) = std::fs::read(&externs) else { return false };
        if self.loading.take().is_some_and(|l| !l.join().unwrap_or(false)) { return false }
        let req = serde_json::json!({"command": "rebuild", "params": {"file": file, "codegen": ["corefn"]}}).to_string();
        let ok = Ide::call(self.port, &req).is_some_and(|r| r["resultType"] == "success");
        let same = ok && std::fs::read(&externs).is_ok_and(|after| after == before);
        // For scripts/watch-test.sh, which checks that this path is taken.
        // PURSC_DEV_LOG: for scripts/watch-test.sh, which checks that this path is taken.
        if std::env::var_os("PURSC_DEV_LOG").is_some() { eprintln!("pursc: purs ide rebuilt {module}: ok={ok} same interface={same}") }
        same
    }
}

impl Drop for Ide {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listening_socket_passes_between_processes_intact() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        unsafe { handoff::send_fd(a.as_raw_fd(), b'Y', Some(listener.as_raw_fd())).unwrap() };
        drop(listener);
        let (byte, fd) = unsafe { handoff::recv_fd(b.as_raw_fd()).unwrap() };
        assert_eq!(byte, b'Y');
        let inherited = unsafe { std::net::TcpListener::from_raw_fd(fd.unwrap()) };
        let _client = std::net::TcpStream::connect(addr).unwrap();
        assert!(inherited.accept().is_ok());
        unsafe { handoff::send_fd(a.as_raw_fd(), b'N', None).unwrap() };
        assert_eq!(unsafe { handoff::recv_fd(b.as_raw_fd()).unwrap() }, (b'N', None));
    }

    #[test]
    fn changes_lists_added_changed_and_removed_files() {
        let dir = std::env::temp_dir().join(format!("pursc-changes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/A.purs"), "a").unwrap();
        std::fs::write(dir.join("src/B.purs"), "b").unwrap();
        let snap = || {
            let mut m = Snapshot::new();
            for e in std::fs::read_dir(dir.join("src")).unwrap().flatten() {
                m.insert(e.path(), (0, std::fs::read(e.path()).unwrap().len() as u64));
            }
            m
        };
        let mut changes = Changes::new(&dir, &[dir.join("src")], snap);
        assert_eq!(changes.wait(Some(Duration::from_millis(50))), None);
        std::fs::write(dir.join("src/A.purs"), "aa").unwrap();
        std::fs::remove_file(dir.join("src/B.purs")).unwrap();
        std::fs::write(dir.join("src/C.purs"), "c").unwrap();
        let mut got = changes.wait(Some(Duration::from_secs(5))).unwrap();
        got.sort();
        assert_eq!(got, ["A", "B", "C"].map(|m| dir.join(format!("src/{m}.purs"))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
