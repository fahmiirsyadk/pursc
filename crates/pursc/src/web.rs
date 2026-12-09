//! Browser builds. purs compiles `src/` and `web/` to ES modules in `output/`, and pursc adds `output/pursc-web.js`, which
//! runs `web.main`. Bundling, CSS and minifying belong to the project's own tools: `web.build` commands run
//! after `pursc build --web`, and `web.dev` commands (watchers) beside `pursc serve`, both with `node_modules/.bin` on
//! PATH. `pursc serve` serves the page unbundled, `/index.js` from `output/`, and reloads it after each rebuild.
use crate::pkg::manifest::Web;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};

const ENTRY: &str = "pursc-web.js";
const RELOAD: &str = "<script type=\"module\">new EventSource(\"/__pursc/reload\").onmessage = () => location.reload();</script>";

/// Writes `output/pursc-web.js`, the module that starts the app: the entry for a bundler, or for the page in dev.
pub fn entry(dir: &Path, web: &Web) -> Result<()> {
    Ok(fs::write(dir.join("output").join(ENTRY), format!("import {{ main }} from \"./{}/index.js\";\nmain();\n", web.main))?)
}

/// A shell command run in `dir` with the project's `node_modules/.bin` first on PATH, as npm scripts do.
pub fn shell(dir: &Path, cmd: &str) -> Command {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(dir.join("node_modules/.bin")).chain(std::env::split_paths(&path))).unwrap_or(path);
    let mut c = Command::new("sh");
    c.current_dir(dir).env("PATH", path).args(["-c", cmd]);
    c
}

/// Copies `web.public` into `out` and runs the `web.build` commands in order.
pub fn build(dir: &Path, web: &Web, out: &Path) -> Result<()> {
    entry(dir, web)?;
    fs::create_dir_all(out)?;
    copy_tree(&dir.join(&web.public), out)?;
    for cmd in &web.build {
        ensure!(shell(dir, cmd).status().with_context(|| format!("running {cmd}"))?.success(), "web.build command failed: {cmd}");
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let Ok(entries) = fs::read_dir(from) else { return Ok(()) };
    for entry in entries {
        let src = entry?.path();
        let dst = to.join(src.file_name().context("unnamed file")?);
        if src.is_dir() {
            fs::create_dir_all(&dst)?;
            copy_tree(&src, &dst)?;
        } else {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

/// The dev server's open live-reload streams.
pub struct Reloader(Arc<Mutex<Vec<TcpStream>>>);

impl Reloader {
    pub fn reload(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain_mut(|c| c.write_all(b"data: reload\n\n").is_ok());
    }
}

/// Serves `roots` (first match wins, and a page request for an extensionless path gets `index.html` for
/// client-side routes), `/output/` from `output`, and `/index.js` as the unbundled entry unless the page brings a
/// bundle of its own, forwarding other requests to `api` when given. HTML pages get the live-reload script.
pub fn listen(port: u16, roots: Vec<PathBuf>, output: PathBuf, api: Option<String>, bundled: bool) -> Result<Reloader> {
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("listening on port {port}"))?;
    let clients = Arc::new(Mutex::new(vec![]));
    let reloader = Reloader(clients.clone());
    let site = Arc::new((roots, output, api, bundled));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (site, clients) = (site.clone(), clients.clone());
            thread::spawn(move || respond(stream, &site.0, &site.1, site.2.as_deref(), site.3, &clients));
        }
    });
    Ok(reloader)
}

fn respond(mut s: TcpStream, roots: &[PathBuf], output: &Path, api: Option<&str>, bundled: bool, clients: &Mutex<Vec<TcpStream>>) -> io::Result<()> {
    let mut reader = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let (mut head, mut page, mut len) = (line.clone(), false, 0);
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        let lower = header.to_ascii_lowercase();
        page |= lower.starts_with("accept:") && lower.contains("text/html");
        if let Some(n) = lower.strip_prefix("content-length:") { len = n.trim().parse().unwrap_or(0) }
        if !lower.starts_with("connection:") { head += &header }
        header.clear();
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/").split(['?', '#']).next().unwrap_or("/");
    if path == "/__pursc/reload" {
        s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-store\r\n\r\n")?;
        clients.lock().unwrap_or_else(|e| e.into_inner()).push(s);
        return Ok(());
    }
    let rel = path.trim_start_matches('/');
    let file = |p: PathBuf| if p.is_dir() { p.join("index.html") } else { p };
    let found = if rel.split('/').any(|p| p == "..") {
        None
    } else if path == "/index.js" && !bundled {
        Some((PathBuf::from(ENTRY), format!("import \"/output/{ENTRY}\";\n").into_bytes()))
    } else {
        let spa = page && !rel.rsplit('/').next().unwrap_or("").contains('.');
        roots.iter().map(|r| file(r.join(rel)))
            .chain(rel.strip_prefix("output/").map(|o| output.join(o)))
            .chain(roots.iter().filter(|_| spa).map(|r| r.join("index.html")))
            .find(|p| p.is_file())
            .and_then(|p| fs::read(&p).ok().map(|b| (p, b)))
    };
    let Some((p, mut body)) = found else {
        let Some(mut up) = api.and_then(|a| TcpStream::connect(a).ok()) else {
            let status = if api.is_some() { "502 Bad Gateway" } else { "404 Not Found" };
            return write!(s, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{status}", status.len());
        };
        write!(up, "{head}connection: close\r\n\r\n")?;
        io::copy(&mut reader.take(len), &mut up)?;
        return io::copy(&mut up, &mut s).map(drop);
    };
    let ty = crate::mime::content_type(&p.to_string_lossy());
    if ty.starts_with("text/html") {
        let html = String::from_utf8_lossy(&body);
        body = match html.rfind("</body>") {
            Some(i) => format!("{}{RELOAD}{}", &html[..i], &html[i..]),
            None => format!("{html}{RELOAD}"),
        }.into_bytes();
    }
    write!(s, "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n", body.len())?;
    s.write_all(&body)
}
